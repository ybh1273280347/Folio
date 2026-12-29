//! Floating selection toolbar, keyboard navigation, text color presets, and color picker.

use super::*;
use crate::ui::FolioTooltipExt as _;

pub(super) fn hsla_for_color_name(name: &str) -> Hsla {
    rgb(crate::annotations::highlight_mark_rgb(name)).into()
}

pub(super) fn hsla_to_hex(color: Hsla) -> String {
    let rgba = gpui::Rgba::from(color);
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        byte(rgba.r),
        byte(rgba.g),
        byte(rgba.b)
    )
}

impl MarkdownPane {
    const TOOLBAR_ITEM_COUNT: usize = 13;

    pub(super) fn close_color_picker(&mut self) {
        self.show_color_picker = false;
        self.color_preset_editing = false;
        self.color_hex_editing = None;
        self.color_hex_error = None;
    }

    pub(super) fn apply_text_color(&mut self, hex: &str, cx: &mut Context<Self>) {
        let Some(rgb_val) = crate::model::parse_rgb_hex(hex) else {
            return;
        };
        let hsla: Hsla = gpui_kit::rgb(rgb_val).into();
        self.visual_editor.update(cx, |editor, cx| {
            let _ = editor.run(
                EditorCommand::ApplyMark(MarkChange::new().with_color(hsla)),
                cx,
            );
        });
        self.close_color_picker();
        cx.notify();
    }

    pub(super) fn clear_text_color(&mut self, cx: &mut Context<Self>) {
        self.visual_editor.update(cx, |editor, cx| {
            let _ = editor.run(
                EditorCommand::ApplyMark(MarkChange::new().clear(MarkKind::Color)),
                cx,
            );
        });
        self.close_color_picker();
        cx.notify();
    }

    pub(super) fn save_text_color_presets(&mut self, presets: Vec<String>, cx: &mut Context<Self>) {
        let sanitized = crate::model::sanitize_text_color_presets(presets);
        self.settings.text_color_presets = sanitized.clone();
        cx.emit(MarkdownEvent::UpdateTextColorPresets(sanitized));
        cx.notify();
    }

    pub(super) fn open_color_hex_editor(
        &mut self,
        target: Option<usize>,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.color_hex_editing = Some(target);
        self.color_hex_error = None;
        let color_hex_input = self.color_hex_input.clone();
        window.defer(cx, move |window, cx| {
            color_hex_input.update(cx, |input, cx| {
                input.set_value(initial, window, cx);
                input.focus(window, cx);
            });
        });
        cx.notify();
    }

    pub(super) fn commit_color_preset_input(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.color_hex_editing else {
            return;
        };
        let raw = self.color_hex_input.read(cx).value().to_string();
        let Some(normalized) = crate::model::normalize_hex_color(&raw) else {
            self.color_hex_error = Some(crate::i18n::markdown::COLOR_HEX_INVALID.get().to_owned());
            cx.notify();
            return;
        };
        let mut presets = self.settings.text_color_presets.clone();
        match target {
            Some(ix) if ix < presets.len() => {
                presets[ix] = normalized;
            }
            _ => {
                if !presets.contains(&normalized)
                    && presets.len() < crate::model::MAX_TEXT_COLOR_PRESETS
                {
                    presets.push(normalized);
                }
            }
        }
        self.color_hex_editing = None;
        self.color_hex_error = None;
        self.save_text_color_presets(presets, cx);
    }

    pub(super) fn delete_color_preset(&mut self, index: usize, cx: &mut Context<Self>) {
        let mut presets = self.settings.text_color_presets.clone();
        if index < presets.len() {
            presets.remove(index);
            self.color_hex_editing = None;
            self.color_hex_error = None;
            self.save_text_color_presets(presets, cx);
        }
    }

    pub(super) fn reset_color_presets(&mut self, cx: &mut Context<Self>) {
        self.color_hex_editing = None;
        self.color_hex_error = None;
        self.save_text_color_presets(crate::model::default_text_color_presets(), cx);
    }


    pub(super) fn clear_toolbar_nav(&mut self) {
        self.toolbar_nav_index = None;
        self.toolbar_color_nav = None;
    }

    pub(super) fn schedule_toolbar_reveal(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let editor_ref = self.visual_editor.clone();
        self.toolbar_rest_task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |pane, cx| {
                if pane.source || pane.formula_editor.is_some() || pane.shift_held {
                    return;
                }
                let ed = editor_ref.read(cx);
                if ed.selection_window_bounds().is_some() && !ed.is_pointer_dragging() {
                    pane.toolbar_ready = true;
                    pane.toolbar_generation = pane.toolbar_generation.wrapping_add(1);
                    cx.notify();
                }
            });
        });
    }

    pub(super) fn on_modifiers_changed(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        let was_shift = self.shift_held;
        self.shift_held = modifiers.shift;
        if was_shift && !self.shift_held {
            let ed = self.visual_editor.read(cx);
            if !self.source
                && self.formula_editor.is_none()
                && !self.toolbar_ready
                && ed.selection_window_bounds().is_some()
                && !ed.is_pointer_dragging()
            {
                self.schedule_toolbar_reveal(Duration::from_millis(160), cx);
            }
        }
    }

    pub(super) fn handle_toolbar_keystroke(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.source
            || self.formula_editor.is_some()
            || !self.visual_editor.read(cx).focus_handle(cx).is_focused(window)
        {
            return false;
        }
        self.shift_held = keystroke.modifiers.shift;
        if self.link_edit.is_some() || self.color_hex_editing.is_some() || self.search.is_open() {
            return false;
        }
        let key = keystroke.key.as_str();
        let mods = keystroke.modifiers;

        // Ctrl+Shift+H with a collapsed caret repeats the most recent block color
        // (Notion-style); non-empty selections fall through to inline highlight.
        if key.eq_ignore_ascii_case("h")
            && (mods.control || mods.platform)
            && mods.shift
            && !mods.alt
            && self.recent_block_color.is_some()
            && self.visual_editor.read(cx).selection_window_bounds().is_none()
        {
            if let Some(target) = self.visual_editor.read(cx).active_block_target()
                && let Some(recent) = self.recent_block_color.clone()
            {
                self.apply_recent_block_color(target, recent, cx);
                return true;
            }
        }

        // Alt+Up lifts keyboard focus into the floating selection toolbar without dropping selection.
        if key == "up" && mods.alt && !mods.shift && !mods.control && !mods.platform {
            if self.visual_editor.read(cx).selection_window_bounds().is_some() {
                if !self.toolbar_ready {
                    self.toolbar_ready = true;
                    self.toolbar_generation = self.toolbar_generation.wrapping_add(1);
                    self.toolbar_rest_task = Task::ready(());
                }
                if self.toolbar_nav_index.is_none() {
                    self.toolbar_nav_index = Some(0);
                }
                self.toolbar_color_nav = None;
                cx.notify();
                return true;
            }
            return false;
        }

        let Some(ix) = self.toolbar_nav_index else {
            return false;
        };
        if self.visual_editor.read(cx).selection_window_bounds().is_none() {
            self.clear_toolbar_nav();
            return false;
        }

        // Sub-navigation inside the color / highlight swatch grid.
        if self.show_color_picker
            && let Some((row, col)) = self.toolbar_color_nav
        {
            let text_len = self.settings.text_color_presets.len();
            let hl_len = HIGHLIGHT_COLORS.len();
            let row_len = if row == 0 { text_len } else { hl_len };
            match key {
                "left" => {
                    if row_len > 0 {
                        self.toolbar_color_nav = Some((row, (col + row_len - 1) % row_len));
                        cx.notify();
                    }
                    return true;
                }
                "right" => {
                    if row_len > 0 {
                        self.toolbar_color_nav = Some((row, (col + 1) % row_len));
                        cx.notify();
                    }
                    return true;
                }
                "tab" => {
                    if row_len > 0 {
                        let next = if mods.shift {
                            (col + row_len - 1) % row_len
                        } else {
                            (col + 1) % row_len
                        };
                        self.toolbar_color_nav = Some((row, next));
                        cx.notify();
                    }
                    return true;
                }
                "up" => {
                    if row == 1 && text_len > 0 {
                        self.toolbar_color_nav = Some((0, col.min(text_len - 1)));
                    } else {
                        self.toolbar_color_nav = None;
                    }
                    cx.notify();
                    return true;
                }
                "down" => {
                    if row == 0 && hl_len > 0 {
                        self.toolbar_color_nav = Some((1, col.min(hl_len - 1)));
                        cx.notify();
                    }
                    return true;
                }
                "enter" | "space" => {
                    self.toolbar_keep_open = true;
                    if row == 0 {
                        if let Some(hex) = self.settings.text_color_presets.get(col).cloned() {
                            self.apply_text_color(&hex, cx);
                        }
                    } else if let Some((name, _, _)) = HIGHLIGHT_COLORS.get(col) {
                        self.apply_highlight_color(name, cx);
                    }
                    self.close_color_picker();
                    self.toolbar_color_nav = None;
                    cx.notify();
                    return true;
                }
                "escape" => {
                    self.close_color_picker();
                    self.toolbar_color_nav = None;
                    cx.notify();
                    return true;
                }
                _ => {
                    self.close_color_picker();
                    self.clear_toolbar_nav();
                    cx.notify();
                    return false;
                }
            }
        }

        match key {
            "left" => {
                let next = (ix + Self::TOOLBAR_ITEM_COUNT - 1) % Self::TOOLBAR_ITEM_COUNT;
                self.toolbar_nav_index = Some(next);
                if next != 5 {
                    self.close_color_picker();
                }
                cx.notify();
                true
            }
            "right" => {
                let next = (ix + 1) % Self::TOOLBAR_ITEM_COUNT;
                self.toolbar_nav_index = Some(next);
                if next != 5 {
                    self.close_color_picker();
                }
                cx.notify();
                true
            }
            "tab" => {
                let next = if mods.shift {
                    (ix + Self::TOOLBAR_ITEM_COUNT - 1) % Self::TOOLBAR_ITEM_COUNT
                } else {
                    (ix + 1) % Self::TOOLBAR_ITEM_COUNT
                };
                self.toolbar_nav_index = Some(next);
                if next != 5 {
                    self.close_color_picker();
                }
                cx.notify();
                true
            }
            "home" => {
                self.toolbar_nav_index = Some(0);
                self.close_color_picker();
                cx.notify();
                true
            }
            "end" => {
                self.toolbar_nav_index = Some(Self::TOOLBAR_ITEM_COUNT - 1);
                self.close_color_picker();
                cx.notify();
                true
            }
            "up" => true,
            "down" => {
                if ix == 5 {
                    self.show_color_picker = true;
                    let first_row = if self.settings.text_color_presets.is_empty() { 1 } else { 0 };
                    self.toolbar_color_nav = Some((first_row, 0));
                } else {
                    self.close_color_picker();
                    self.clear_toolbar_nav();
                }
                cx.notify();
                true
            }
            "enter" | "space" => {
                self.activate_toolbar_item(ix, window, cx);
                true
            }
            "escape" => {
                if self.show_color_picker {
                    self.close_color_picker();
                } else {
                    self.clear_toolbar_nav();
                }
                cx.notify();
                true
            }
            _ => {
                self.close_color_picker();
                self.clear_toolbar_nav();
                cx.notify();
                false
            }
        }
    }

    pub(super) fn activate_toolbar_item(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        match index {
            0 => {
                self.toolbar_keep_open = true;
                self.run_command(EditorCommand::ToggleMark(MarkKind::Bold), cx);
            }
            1 => {
                self.toolbar_keep_open = true;
                self.run_command(EditorCommand::ToggleMark(MarkKind::Strikethrough), cx);
            }
            2 => {
                self.toolbar_keep_open = true;
                self.run_command(EditorCommand::ToggleMark(MarkKind::Italic), cx);
            }
            3 => {
                self.toolbar_keep_open = true;
                self.run_command(EditorCommand::ToggleMark(MarkKind::Underline), cx);
            }
            4 => {
                self.toolbar_keep_open = true;
                self.run_command(EditorCommand::ToggleMark(MarkKind::Code), cx);
            }
            5 => {
                if self.show_color_picker {
                    self.close_color_picker();
                    self.toolbar_color_nav = None;
                } else {
                    self.show_color_picker = true;
                    let first_row = if self.settings.text_color_presets.is_empty() { 1 } else { 0 };
                    self.toolbar_color_nav = Some((first_row, 0));
                }
                cx.notify();
            }
            6 => {
                self.clear_toolbar_nav();
                if self.link_edit.is_some() {
                    self.close_link_edit(true, window, cx);
                } else {
                    let current = self.visual_editor.read(cx).link_at_caret();
                    self.open_link_edit_from_editor(current, window, cx);
                }
            }
            7 => {
                self.clear_toolbar_nav();
                if let Some(bounds) = self.visual_editor.read(cx).selection_window_bounds() {
                    self.open_new_footnote_edit(bounds, window, cx);
                }
            }
            8 => {
                self.clear_toolbar_nav();
                self.open_search(window, cx);
            }
            9 => {
                self.clear_toolbar_nav();
                self.create_or_focus_annotation(window, cx);
            }
            10 => {
                self.clear_toolbar_nav();
                if let Some(text) = self.visual_editor.read(cx).selected_plain_text() {
                    let pane_bounds = self.scroll.bounds();
                    let anchor = self
                        .visual_editor
                        .read(cx)
                        .selection_window_bounds()
                        .map(|b| {
                            let toolbar_w = px(420.);
                            let rel_x = (b.center().x - pane_bounds.origin.x - toolbar_w / 2.)
                                .max(px(12.))
                                .min((pane_bounds.size.width - toolbar_w - px(12.)).max(px(12.)));
                            let raw_y = b.origin.y - pane_bounds.origin.y - px(48.);
                            let rel_y = if raw_y >= px(8.) {
                                raw_y
                            } else {
                                b.bottom() - pane_bounds.origin.y + px(8.)
                            };
                            point(rel_x, rel_y + px(44.))
                        });
                    crate::translate::TranslatePopover::open_and_translate(
                        self,
                        text,
                        anchor,
                        cx,
                        |this| &mut this.translate,
                    );
                }
            }
            11 => {
                self.clear_toolbar_nav();
                let editor = self.visual_editor.read(cx);
                if let Some((text, occurrence)) = editor.selected_quote_and_occurrence()
                    .or_else(|| editor.selected_plain_text().map(|s| (s, 0)))
                    && !text.trim().is_empty()
                    && let Some(bounds) = editor.selection_window_bounds()
                {
                    self.toolbar_ready = false;
                    let question = crate::ai::Question::new(text, crate::ai::QuestionSource::Markdown {
                        path: self.path.clone(), occurrence,
                    });
                    if let BlockSelection::Text { head, .. } = *editor.model().selection() {
                        self.visual_editor.update(cx, |editor, cx| {
                            editor.set_selection(BlockSelection::caret(head), cx).expect("current selection endpoint");
                        });
                    }
                    cx.emit(MarkdownEvent::Question(question, bounds.origin));
                    cx.notify();
                }
            }
            12 => {
                self.clear_toolbar_nav();
                let visual = self.visual_editor.read(cx);
                let quote_pair = visual.selected_quote_and_occurrence().or_else(|| {
                    visual
                        .selected_plain_text()
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| (s, 0))
                });
                if let Some((quote, occurrence)) = quote_pair {
                    let (heading_path, line_hint) = self.active_heading_context();
                    cx.emit(MarkdownEvent::SendToCanvas {
                        quote,
                        occurrence,
                        heading_path,
                        line_hint,
                    });
                }
            }
            _ => {}
        }
    }

    pub(super) fn render_floating_selection_toolbar(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.source || !self.toolbar_ready || self.formula_editor.is_some() {
            return None;
        }
        let editor = self.visual_editor.read(cx);
        if editor.is_pointer_dragging() {
            return None;
        }
        let sel_bounds = editor.selection_window_bounds()?;
        let marks = editor.model().active_marks();
        let palette = crate::theme::palette();

        let toolbar_w = px(420.);
        let rel_x = (sel_bounds.center().x - pane_origin.x - toolbar_w / 2.)
            .max(px(12.))
            .min((pane_size.width - toolbar_w - px(12.)).max(px(12.)));
        let has_question = self.question_ranges.as_ref().is_some_and(|(_, _, _, ranges)| {
            ranges.iter().any(|(_, selection)| selection == editor.model().selection())
        });
        let raw_y = sel_bounds.origin.y - pane_origin.y - if has_question { px(68.) } else { px(48.) };
        let placed_above = raw_y >= px(8.);
        let rel_y = if placed_above {
            raw_y
        } else {
            sel_bounds.bottom() - pane_origin.y + px(8.)
        };

        let accent_bg = palette.accent_alpha(0.16);
        let accent_hover = palette.accent_alpha(0.24);
        let accent_active = palette.accent_alpha(0.32);
        let accent_fg = gpui_kit::rgb(palette.accent);
        let text_fg = gpui_kit::rgb(palette.text);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let pressed_bg = gpui_kit::rgb(palette.pressed);
        let nav_focus = if self.toolbar_color_nav.is_none() {
            self.toolbar_nav_index
        } else {
            None
        };

        let tool_btn = move |id: &'static str,
                             btn_idx: usize,
                             active: bool,
                             content: AnyElement,
                             on_click: Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>| {
            let focused = nav_focus == Some(btn_idx);
            div()
                .id(id)
                .w(px(28.))
                .h(px(28.))
                .rounded(RADIUS.chip)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(active, |s| {
                    s.bg(accent_bg)
                        .text_color(accent_fg)
                        .hover(move |h| h.bg(accent_hover))
                        .active(move |a| a.bg(accent_active))
                })
                .when(!active, |s| {
                    s.text_color(text_fg)
                        .hover(move |h| h.bg(hover_bg))
                        .active(move |a| a.bg(pressed_bg))
                })
                .when(focused, |s| {
                    s.bg(accent_bg)
                        .text_color(accent_fg)
                        .border_1()
                        .border_color(accent_fg)
                })
                .child(content)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(on_click)
        };

        let divider_color = palette.divider();
        let sep = move || {
            div()
                .w(px(1.))
                .h(px(16.))
                .mx(SPACING.inline_tight)
                .bg(divider_color)
        };

        let active_hl_rgb = HIGHLIGHT_COLORS
            .iter()
            .find(|(name, _, _)| *name == self.active_highlight_color)
            .map(|(_, _, hex)| *hex)
            .unwrap_or(0xfacc15);

        let pill = div()
            .id("md-floating-toolbar")
            .h(px(38.))
            .px(SPACING.inset_compact)
            .rounded_full()
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.popover_shadow())
            .flex()
            .items_center()
            .gap(SPACING.inline_tight)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // 1. B / S / I / U / <>
            .child(tool_btn(
                "ft-bold",
                0,
                marks.has(MarkKind::Bold),
                crate::ui::icon(IconName::Bold).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.toolbar_keep_open = true;
                    pane.run_command(EditorCommand::ToggleMark(MarkKind::Bold), cx);
                    pane.defer_focus_visual(window, cx);
                })),
            ))
            .child(tool_btn(
                "ft-strike",
                1,
                marks.has(MarkKind::Strikethrough),
                crate::ui::icon(IconName::Strikethrough).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.toolbar_keep_open = true;
                    pane.run_command(EditorCommand::ToggleMark(MarkKind::Strikethrough), cx);
                    pane.defer_focus_visual(window, cx);
                })),
            ))
            .child(tool_btn(
                "ft-italic",
                2,
                marks.has(MarkKind::Italic),
                crate::ui::icon(IconName::Italic).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.toolbar_keep_open = true;
                    pane.run_command(EditorCommand::ToggleMark(MarkKind::Italic), cx);
                    pane.defer_focus_visual(window, cx);
                })),
            ))
            .child(tool_btn(
                "ft-underline",
                3,
                marks.has(MarkKind::Underline),
                crate::ui::icon(IconName::Underline).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.toolbar_keep_open = true;
                    pane.run_command(EditorCommand::ToggleMark(MarkKind::Underline), cx);
                    pane.defer_focus_visual(window, cx);
                })),
            ))
            .child(tool_btn(
                "ft-code",
                4,
                marks.has(MarkKind::Code),
                crate::ui::icon(IconName::Code).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.toolbar_keep_open = true;
                    pane.run_command(EditorCommand::ToggleMark(MarkKind::Code), cx);
                    pane.defer_focus_visual(window, cx);
                })),
            ))
            .child(sep())
            // 2. 'A' Text Color & Highlight Picker
            .child(
                div()
                    .id("ft-highlight-a")
                    .w(px(28.))
                    .h(px(26.))
                    .rounded(RADIUS.chip)
                    .bg(if self.show_color_picker || marks.color().is_some() || marks.highlight().is_some() || nav_focus == Some(5) {
                        accent_bg
                    } else {
                        hover_bg
                    })
                    .when(nav_focus == Some(5), |s| {
                        s.border_1().border_color(accent_fg)
                    })
                    .hover(move |s| s.bg(accent_hover))
                    .active(move |s| s.bg(accent_active))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(marks.color().unwrap_or_else(|| accent_fg.into()))
                            .child("A"),
                    )
                    .child(
                        div()
                            .w(px(14.))
                            .h(px(3.))
                            .rounded_full()
                            .bg(marks.highlight().unwrap_or_else(|| rgb(active_hl_rgb).into())),
                    )
                    .on_click(cx.listener(|pane, _, _, cx| {
                        if pane.show_color_picker {
                            pane.close_color_picker();
                        } else {
                            pane.show_color_picker = true;
                        }
                        cx.notify();
                    })),
            )
            .child(sep())
            // 5. Link
            .child(tool_btn(
                "ft-link",
                6,
                marks.has(MarkKind::Link) || self.link_edit.is_some(),
                crate::ui::icon(IconName::Link).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.clear_toolbar_nav();
                    if pane.link_edit.is_some() {
                        pane.close_link_edit(true, window, cx);
                    } else {
                        let current = pane.visual_editor.read(cx).link_at_caret();
                        pane.open_link_edit_from_editor(current, window, cx);
                    }
                })),
            ))
            .child(sep())
            // 6. Footnote selected text
            .child(tool_btn(
                "ft-footnote",
                7,
                self.footnote_edit.is_some(),
                crate::ui::icon(IconName::TextQuote).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.clear_toolbar_nav();
                    if let Some(bounds) = pane.visual_editor.read(cx).selection_window_bounds() {
                        pane.open_new_footnote_edit(bounds, window, cx);
                    }
                })),
            ))
            .child(sep())
            // 7. Search selected text
            .child(tool_btn(
                "ft-search",
                8,
                self.search.is_open(),
                crate::ui::icon(IconName::Search).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.clear_toolbar_nav();
                    pane.open_search(window, cx);
                })),
            ))
            // 7. Add Comment / Annotation (💬+)
            .child(tool_btn(
                "ft-comment",
                9,
                self.active_annotation_id.is_some(),
                crate::ui::icon(IconName::MessageSquarePlus).into_any_element(),
                Box::new(cx.listener(|pane, _, window, cx| {
                    pane.clear_toolbar_nav();
                    pane.create_or_focus_annotation(window, cx);
                })),
            ))
            // 9. Translate selection
            .child(tool_btn(
                "ft-translate",
                10,
                self.translate.is_open(),
                crate::ui::icon(IconName::Languages).into_any_element(),
                Box::new(cx.listener(move |pane, _, window, cx| {
                    pane.clear_toolbar_nav();
                    if let Some(text) = pane.visual_editor.read(cx).selected_plain_text() {
                        let anchor = point(rel_x, rel_y + px(44.));
                        crate::translate::TranslatePopover::open_and_translate(
                            pane,
                            text,
                            Some(anchor),
                            cx,
                            |this| &mut this.translate,
                        );
                    }
                    pane.defer_focus_visual(window, cx);
                })),
            ))
            // 10. Ask AI (问 AI)
            .child(tool_btn(
                "ft-ask-ai",
                11,
                false,
                crate::ui::icon(IconName::Sparkles).into_any_element(),
                Box::new(cx.listener(move |pane, _, window, cx| {
                    pane.activate_toolbar_item(11, window, cx);
                })),
            ))
            // 11. Send to Canvas (添加到画布)
            .child({
                let has_highlight = marks.has(MarkKind::Highlight);
                tool_btn(
                    "ft-send-to-canvas",
                    12,
                    false,
                    crate::ui::icon(IconName::LayoutGrid).into_any_element(),
                    Box::new(cx.listener(move |pane, _, _window, cx| {
                        pane.clear_toolbar_nav();
                        let quote_pair = {
                            let visual = pane.visual_editor.read(cx);
                            visual
                                .selected_quote_and_occurrence()
                                .or_else(|| {
                                    visual
                                        .selected_plain_text()
                                        .filter(|s| !s.trim().is_empty())
                                        .map(|s| (s, 0))
                                })
                        };
                        if let Some((quote, occurrence)) = quote_pair {
                            // Bind every Markdown canvas excerpt to a real highlight so the
                            // bottom-right canvas badge appears directly on the highlight.
                            if !has_highlight {
                                let hsla = hsla_for_color_name(&pane.active_highlight_color);
                                pane.visual_editor.update(cx, |editor, cx| {
                                    let _ = editor.run(
                                        EditorCommand::ApplyMark(
                                            MarkChange::new().with_highlight(hsla),
                                        ),
                                        cx,
                                    );
                                });
                            }
                            let (heading_path, line_hint) = pane.active_heading_context();
                            cx.emit(MarkdownEvent::SendToCanvas {
                                quote,
                                occurrence,
                                heading_path,
                                line_hint,
                            });
                        }
                    })),
                )
            });

        let animated_pill = pill.with_animation(
            ("md-floating-toolbar-enter", self.toolbar_generation),
            Animation::new(Duration::from_millis(160)),
            |el, t| {
                let geometry = gpui_kit::base::animation::cubic_bezier(0.22, 1.0, 0.36, 1.0)(t);
                let opacity = (t * 160.0 / 140.0).clamp(0.0, 1.0);
                el.relative()
                    .top(px(-3.0 * (1.0 - geometry)))
                    .opacity(opacity)
            },
        );
        let mut stack = div()
            .absolute()
            .left(rel_x)
            .top(rel_y)
            .flex()
            .flex_col()
            .gap(SPACING.inline)
            .child(animated_pill);

        if self.show_color_picker {
            let current_text_hex = marks.color().map(hsla_to_hex);
            let presets = &self.settings.text_color_presets;
            let preset_count = presets.len();
            let at_limit = preset_count >= crate::model::MAX_TEXT_COLOR_PRESETS;

            let text_swatches = presets.iter().enumerate().map(|(ix, hex)| {
                let hex_owned = hex.clone();
                let rgb_val = crate::model::parse_rgb_hex(hex).unwrap_or(0x1f2328);
                let selected = current_text_hex.as_deref() == Some(hex.as_str());
                let editing_this = self.color_hex_editing == Some(Some(ix));
                let kb_focused = self.toolbar_color_nav == Some((0, ix));
                let ring = if kb_focused {
                    accent_fg
                } else if editing_this {
                    rgb(0x165dff)
                } else if selected {
                    text_fg
                } else {
                    gpui_kit::rgb(palette.surface)
                };
                div()
                    .id(SharedString::from(format!("md-text-color-swatch-{ix}")))
                    .relative()
                    .w(px(22.))
                    .h(px(22.))
                    .rounded_full()
                    .bg(gpui_kit::rgb(rgb_val))
                    .border_2()
                    .border_color(ring)
                    .cursor_pointer()
                    .when(self.color_preset_editing, |el| {
                        let delete_ix = ix;
                        el.child(
                            div()
                                .id(SharedString::from(format!("md-text-color-del-{ix}")))
                                .absolute()
                                .top(px(-4.))
                                .right(px(-4.))
                                .w(px(13.))
                                .h(px(13.))
                                .rounded_full()
                                .bg(rgb(0x1f2328))
                                .border_1()
                                .border_color(rgb(0xffffff))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .child(
                                    crate::ui::icon(IconName::Close)
                                        .w(px(8.))
                                        .h(px(8.))
                                        .text_color(rgb(0xffffff)),
                                )
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    cx.stop_propagation();
                                    pane.delete_color_preset(delete_ix, cx);
                                })),
                        )
                    })
                    .on_click(cx.listener(move |pane, _, window, cx| {
                        if pane.color_preset_editing {
                            pane.open_color_hex_editor(Some(ix), hex_owned.clone(), window, cx);
                        } else {
                            pane.toolbar_keep_open = true;
                            pane.apply_text_color(&hex_owned, cx);
                            pane.defer_focus_visual(window, cx);
                        }
                    }))
            });

            let hl_swatches = HIGHLIGHT_COLORS.iter().enumerate().map(|(ix, (name, _, hex))| {
                let cname = (*name).to_owned();
                let selected = self.active_highlight_color == *name;
                let kb_focused = self.toolbar_color_nav == Some((1, ix));
                div()
                    .id(SharedString::from(format!("md-hl-swatch-{name}")))
                    .w(px(22.))
                    .h(px(22.))
                    .rounded_full()
                    .bg(gpui_kit::rgb(*hex))
                    .border_2()
                    .border_color(if kb_focused {
                        accent_fg
                    } else if selected {
                        text_fg
                    } else {
                        gpui_kit::rgb(palette.surface)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |pane, _, window, cx| {
                        pane.toolbar_keep_open = true;
                        pane.apply_highlight_color(&cname, cx);
                        pane.defer_focus_visual(window, cx);
                    }))
            });

            let preview_rgb =
                crate::model::parse_rgb_hex(self.color_hex_input.read(cx).value().as_ref());

            stack = stack.child(crate::ui::popover_enter(
                div()
                    .w(px(284.))
                    .px(SPACING.inset)
                    .py(SPACING.stack)
                    .rounded(RADIUS.card)
                    .bg(palette.elevated_surface())
                    .border_1()
                    .border_color(palette.card_border())
                    .shadow(palette.popover_shadow())
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Section 1: Text Foreground Color
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_medium()
                                            .text_color(rgb(0x57606a))
                                            .child(crate::i18n::markdown::TEXT_COLOR_LABEL.get()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0x8c959f))
                                            .child(format!(
                                                "{}/{}",
                                                preset_count,
                                                crate::model::MAX_TEXT_COLOR_PRESETS
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .when(self.color_preset_editing, |el| {
                                        el.child(
                                            div()
                                                .id("md-tc-reset")
                                                .px(SPACING.inset_compact)
                                                .py(SPACING.inline_tight)
                                                .rounded(RADIUS.chip)
                                                .text_xs()
                                                .text_color(rgb(0x57606a))
                                                .hover(|s| s.bg(rgb(0xf2f3f5)))
                                                .active(|s| s.bg(rgb(crate::ui::PRESSED_BG)))
                                                .cursor_pointer()
                                                .child(crate::i18n::markdown::COLOR_PRESET_RESET.get())
                                                .on_click(cx.listener(|pane, _, _, cx| {
                                                    pane.reset_color_presets(cx);
                                                })),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id("md-tc-edit-toggle")
                                            .px(SPACING.inset_compact)
                                            .py(SPACING.inline_tight)
                                            .rounded(RADIUS.chip)
                                            .text_xs()
                                            .text_color(if self.color_preset_editing {
                                                rgb(0x165dff)
                                            } else {
                                                rgb(0x57606a)
                                            })
                                            .hover(|s| s.bg(rgb(0xf2f3f5)))
                                            .active(|s| s.bg(rgb(crate::ui::PRESSED_BG)))
                                            .cursor_pointer()
                                            .child(if self.color_preset_editing {
                                                crate::i18n::markdown::COLOR_PRESETS_DONE.get()
                                            } else {
                                                crate::i18n::markdown::COLOR_PRESETS_EDIT.get()
                                            })
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                pane.color_preset_editing = !pane.color_preset_editing;
                                                if !pane.color_preset_editing {
                                                    pane.color_hex_editing = None;
                                                    pane.color_hex_error = None;
                                                }
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id("md-tc-clear")
                                            .px(SPACING.inset_compact)
                                            .py(SPACING.inline_tight)
                                            .rounded(RADIUS.chip)
                                            .text_xs()
                                            .text_color(rgb(0x57606a))
                                            .hover(|s| s.bg(rgb(0xf2f3f5)))
                                            .active(|s| s.bg(rgb(crate::ui::PRESSED_BG)))
                                            .cursor_pointer()
                                            .child(crate::i18n::common::CLEAR.get())
                                            .on_click(cx.listener(|pane, _, window, cx| {
                                                pane.clear_text_color(cx);
                                                pane.defer_focus_visual(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(SPACING.inline)
                            .children(text_swatches)
                            .when(!at_limit, |el| {
                                el.child(
                                    div()
                                        .id("md-tc-add")
                                        .w(px(22.))
                                        .h(px(22.))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(rgb(0xd0d7de))
                                        .bg(rgb(0xf8f9fa))
                                        .hover(|s| s.bg(rgb(0xeeeeec)))
                                        .active(|s| s.bg(rgb(crate::ui::PRESSED_BG)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .child(
                                            crate::ui::icon(IconName::Plus)
                                                .w(px(12.))
                                                .h(px(12.))
                                                .text_color(rgb(0x57606a)),
                                        )
                                        .folio_tooltip(
                                            "md-toolbar",
                                            crate::i18n::markdown::COLOR_PRESET_ADD.get(),
                                        )
                                        .on_click(cx.listener(|pane, _, window, cx| {
                                            pane.open_color_hex_editor(
                                                None,
                                                "#".to_owned(),
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                            }),
                    )
                    .when(self.color_hex_editing.is_some(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline_tight)
                                .pt(SPACING.inline_tight)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline)
                                        .child(
                                            div()
                                                .w(px(18.))
                                                .h(px(18.))
                                                .rounded_full()
                                                .bg(gpui_kit::rgb(preview_rgb.unwrap_or(0xf2f3f5)))
                                                .border_1()
                                                .border_color(if preview_rgb.is_some() {
                                                    rgb(0xd0d7de)
                                                } else {
                                                    rgb(0xdc2626)
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(crate::ui::TextField::new(&self.color_hex_input).compact()),
                                        )
                                        .child(
                                            div()
                                                .id("md-tc-hex-save")
                                                .w(px(24.))
                                                .h(px(24.))
                                                .rounded(RADIUS.chip)
                                                .bg(rgb(0x165dff))
                                                .hover(|s| s.bg(rgb(0x0e4ad9)))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .child(
                                                    crate::ui::icon(IconName::Check)
                                                        .w(px(13.))
                                                        .h(px(13.))
                                                        .text_color(rgb(0xffffff)),
                                                )
                                                .on_click(cx.listener(|pane, _, _, cx| {
                                                    pane.commit_color_preset_input(cx);
                                                })),
                                        )
                                        .child(
                                            div()
                                                .id("md-tc-hex-cancel")
                                                .w(px(24.))
                                                .h(px(24.))
                                                .rounded(RADIUS.chip)
                                                .hover(|s| s.bg(rgb(0xf2f3f5)))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .child(
                                                    crate::ui::icon(IconName::Close)
                                                        .w(px(13.))
                                                        .h(px(13.))
                                                        .text_color(rgb(0x57606a)),
                                                )
                                                .on_click(cx.listener(|pane, _, _, cx| {
                                                    pane.color_hex_editing = None;
                                                    pane.color_hex_error = None;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .when_some(self.color_hex_error.clone(), |col, err| {
                                    col.child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0xdc2626))
                                            .child(err),
                                    )
                                }),
                        )
                    })
                    .child(div().h(px(1.)).bg(gpui_kit::rgb(crate::theme::palette().divider)))
                    // Section 2: Highlight Background
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(rgb(0x57606a))
                                    .child(crate::i18n::markdown::HIGHLIGHTER_LABEL.get()),
                            )
                            .child(
                                div()
                                    .id("md-hl-clear")
                                    .px(SPACING.inset_compact)
                                    .py(SPACING.inline_tight)
                                    .rounded(RADIUS.chip)
                                    .text_xs()
                                    .text_color(rgb(0x57606a))
                                    .hover(|s| s.bg(rgb(0xf2f3f5)))
                                    .active(|s| s.bg(rgb(crate::ui::PRESSED_BG)))
                                    .cursor_pointer()
                                    .child(crate::i18n::common::CLEAR.get())
                                    .on_click(cx.listener(|pane, _, window, cx| {
                                        pane.clear_highlight(cx);
                                        pane.defer_focus_visual(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .children(hl_swatches),
                    ),
                "md-color-picker-pop",
                crate::ui::PopoverDirection::Down,
            ));
        }

        Some(deferred(stack).into_any_element())
    }
}
