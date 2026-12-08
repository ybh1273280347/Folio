use super::*;
use crate::markdown::links::{MarkdownLinkTarget, classify_markdown_link};
use gpui_kit::base::text::TextView;
use std::time::{Duration, SystemTime};

const PREVIEW_MAX_BYTES: usize = 16 * 1024;
const HOVER_LEAVE_LINK_MS: u64 = 180;
const HOVER_LEAVE_POPOVER_MS: u64 = 120;

#[derive(Clone, Debug)]
pub(super) struct LinkHoverState {
    pub info: markdown_editor::HoveredLinkInfo,
    pub target: LinkHoverTarget,
    pub card_hovered: bool,
    pub bridge_hovered: bool,
    pub link_hovered: bool,
    pub copied: bool,
}

impl LinkHoverState {
    fn in_popover(&self) -> bool {
        self.card_hovered || self.bridge_hovered
    }

    fn in_hotzone(&self) -> bool {
        self.link_hovered || self.card_hovered || self.bridge_hovered
    }
}

#[derive(Clone, Debug)]
pub(super) enum LinkHoverTarget {
    External,
    InternalMarkdown {
        title: String,
        anchor: Option<String>,
        body: String,
        truncated: bool,
    },
    LocalOther {
        exists: bool,
    },
    SameDocAnchor,
}

#[derive(Clone, Debug)]
pub(super) struct LinkPreviewCache {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
    body: String,
    truncated: bool,
}

#[derive(Clone, Debug)]
pub(super) struct LinkEditSession {
    pub span: Option<(BlockId, std::ops::Range<usize>)>,
    pub anchor_bounds: Bounds<Pixels>,
    pub is_existing_link: bool,
}

impl MarkdownPane {
    pub(super) fn handle_link_hovered(
        &mut self,
        url: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        if self.source || self.link_edit.is_some() {
            if self.link_hover.take().is_some() {
                self.cancel_link_hover_dismiss();
                cx.notify();
            }
            return;
        }

        let Some(url) = url else {
            if let Some(state) = self.link_hover.as_mut() {
                state.link_hovered = false;
                if !state.in_popover() {
                    self.schedule_link_hover_dismiss(HOVER_LEAVE_LINK_MS, cx);
                }
            }
            return;
        };

        // Ignore links underneath the floating card while the pointer is inside the card.
        if self.is_link_popover_hovered() {
            return;
        }

        // Avoid popping over an active text selection / floating formatting toolbar.
        if self.visual_editor.read(cx).selection_window_bounds().is_some() {
            return;
        }

        let Some(info) = self.visual_editor.read(cx).hovered_link_info() else {
            return;
        };

        if let Some(existing) = self.link_hover.as_mut()
            && existing.info.block == info.block
            && existing.info.range == info.range
            && existing.info.url == url
        {
            existing.info.bounds = info.bounds;
            existing.link_hovered = true;
            self.cancel_link_hover_dismiss();
            cx.notify();
            return;
        }

        let target = self.resolve_link_hover_target(info.url.as_ref());
        self.link_preview_scroll.set_offset(point(px(0.), px(0.)));
        self.cancel_link_hover_dismiss();
        self.link_hover = Some(LinkHoverState {
            info,
            target,
            card_hovered: false,
            bridge_hovered: false,
            link_hovered: true,
            copied: false,
        });
        cx.notify();
    }

    pub(super) fn set_link_card_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        let Some(state) = self.link_hover.as_mut() else {
            return;
        };
        if state.card_hovered == hovered {
            return;
        }
        state.card_hovered = hovered;
        if state.in_hotzone() {
            self.cancel_link_hover_dismiss();
        } else {
            self.schedule_link_hover_dismiss(HOVER_LEAVE_POPOVER_MS, cx);
        }
    }

    pub(super) fn set_link_bridge_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        let Some(state) = self.link_hover.as_mut() else {
            return;
        };
        if state.bridge_hovered == hovered {
            return;
        }
        state.bridge_hovered = hovered;
        if state.in_hotzone() {
            self.cancel_link_hover_dismiss();
        } else {
            self.schedule_link_hover_dismiss(HOVER_LEAVE_POPOVER_MS, cx);
        }
    }

    pub(super) fn is_link_popover_hovered(&self) -> bool {
        self.link_hover
            .as_ref()
            .is_some_and(LinkHoverState::in_popover)
    }

    pub(super) fn dismiss_link_hover(&mut self, cx: &mut Context<Self>) {
        self.cancel_link_hover_dismiss();
        if self.link_hover.take().is_some() {
            cx.notify();
        }
    }

    fn cancel_link_hover_dismiss(&mut self) {
        self.link_hover_gen = self.link_hover_gen.wrapping_add(1);
        self.link_hover_dismiss_task = Task::ready(());
    }

    fn schedule_link_hover_dismiss(&mut self, delay_ms: u64, cx: &mut Context<Self>) {
        self.link_hover_gen = self.link_hover_gen.wrapping_add(1);
        let generation = self.link_hover_gen;
        self.link_hover_dismiss_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay_ms))
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.link_hover_gen != generation {
                    return;
                }
                if pane
                    .link_hover
                    .as_ref()
                    .is_some_and(|s| !s.in_hotzone())
                {
                    pane.link_hover = None;
                    cx.notify();
                }
            });
        });
    }

    fn copy_hovered_link(&mut self, url: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(url));
        if let Some(state) = self.link_hover.as_mut() {
            state.copied = true;
            cx.notify();
        }
        self.link_hover_copied_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1200))
                .await;
            let _ = this.update(cx, |pane, cx| {
                if let Some(state) = pane.link_hover.as_mut()
                    && state.copied
                {
                    state.copied = false;
                    cx.notify();
                }
            });
        });
    }

    fn resolve_link_hover_target(&self, raw_url: &str) -> LinkHoverTarget {
        let trimmed = raw_url.trim();
        if trimmed.starts_with('#') {
            return LinkHoverTarget::SameDocAnchor;
        }
        match classify_markdown_link(&self.path, self.project_root.as_deref(), trimmed) {
            MarkdownLinkTarget::External(_) => LinkHoverTarget::External,
            MarkdownLinkTarget::Local { path, anchor } => {
                let resolved = dunce::canonicalize(&path).unwrap_or(path);
                let exists = resolved.is_file();
                if exists && crate::files::is_markdown(&resolved.to_string_lossy()) {
                    let title = resolved
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| resolved.to_string_lossy().into_owned());
                    let (body, truncated) = self.load_markdown_preview_body(&resolved);
                    let decoded_anchor = anchor
                        .filter(|a| !a.is_empty())
                        .map(|a| crate::files::percent_decode(&a));
                    LinkHoverTarget::InternalMarkdown {
                        title,
                        anchor: decoded_anchor,
                        body,
                        truncated,
                    }
                } else {
                    LinkHoverTarget::LocalOther { exists }
                }
            }
            MarkdownLinkTarget::Invalid(_) => LinkHoverTarget::External,
        }
    }

    fn load_markdown_preview_body(&self, path: &std::path::Path) -> (String, bool) {
        let Ok(meta) = std::fs::metadata(path) else {
            return (String::new(), false);
        };
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let len = meta.len();

        if let Some(cache) = self.link_preview_cache.borrow().as_ref()
            && cache.path == path
            && cache.modified == modified
            && cache.len == len
        {
            return (cache.body.clone(), cache.truncated);
        }

        let Ok(raw) = std::fs::read_to_string(path) else {
            return (String::new(), false);
        };
        let body_slice =
            markdown_editor::split_frontmatter(&raw).map_or(raw.as_str(), |header| header.body);
        let trimmed = body_slice.trim();
        let (body, truncated) = truncate_preview_markdown(trimmed, PREVIEW_MAX_BYTES);

        *self.link_preview_cache.borrow_mut() = Some(LinkPreviewCache {
            path: path.to_path_buf(),
            modified,
            len,
            body: body.clone(),
            truncated,
        });
        (body, truncated)
    }

    pub(super) fn open_link_edit_for_info(
        &mut self,
        info: markdown_editor::HoveredLinkInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_link_hover(cx);
        self.show_color_picker = false;
        self.link_edit = Some(LinkEditSession {
            span: Some((info.block, info.range)),
            anchor_bounds: info.bounds,
            is_existing_link: true,
        });
        self.populate_and_focus_link_inputs(
            info.url.to_string(),
            info.text.to_string(),
            window,
            cx,
        );
        cx.notify();
    }

    pub(super) fn open_link_edit_from_editor(
        &mut self,
        initial_url: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_link_hover(cx);
        self.show_color_picker = false;
        let editor = self.visual_editor.read(cx);
        if let Some(info) = editor.link_span_at_caret() {
            let url = initial_url
                .map(|u| u.to_string())
                .unwrap_or_else(|| info.url.to_string());
            self.link_edit = Some(LinkEditSession {
                span: Some((info.block, info.range)),
                anchor_bounds: info.bounds,
                is_existing_link: true,
            });
            self.populate_and_focus_link_inputs(url, info.text.to_string(), window, cx);
            cx.notify();
            return;
        }
        if let Some((block, range, text, bounds)) = editor.selection_text_span() {
            let url = initial_url.map(|u| u.to_string()).unwrap_or_default();
            let is_existing = !url.is_empty();
            self.link_edit = Some(LinkEditSession {
                span: Some((block, range)),
                anchor_bounds: bounds,
                is_existing_link: is_existing,
            });
            self.populate_and_focus_link_inputs(url, text.to_string(), window, cx);
            cx.notify();
            return;
        }
        let Some(bounds) = editor
            .selection_window_bounds()
            .or_else(|| editor.caret_window_bounds())
        else {
            return;
        };
        let url = initial_url.map(|u| u.to_string()).unwrap_or_default();
        let text = editor.selected_plain_text().unwrap_or_default();
        let is_existing = !url.is_empty();
        self.link_edit = Some(LinkEditSession {
            span: None,
            anchor_bounds: bounds,
            is_existing_link: is_existing,
        });
        self.populate_and_focus_link_inputs(url, text, window, cx);
        cx.notify();
    }

    fn populate_and_focus_link_inputs(
        &self,
        url: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let link_input = self.link_input.clone();
        let link_text_input = self.link_text_input.clone();
        window.defer(cx, move |window, cx| {
            link_text_input.update(cx, |input, cx| {
                input.set_value(text, window, cx);
            });
            link_input.update(cx, |input, cx| {
                input.set_value(url, window, cx);
                input.focus(window, cx);
            });
        });
    }

    pub(super) fn apply_link_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.link_edit.take() else {
            return;
        };
        let url = self.link_input.read(cx).value().trim().to_string();
        let text = self.link_text_input.read(cx).value().to_string();
        let text_arg = (!text.trim().is_empty()).then_some(text.as_str());
        let url_arg = (!url.is_empty()).then_some(url.as_str());

        self.visual_editor.update(cx, |editor, cx| {
            if let Some((block, range)) = session.span {
                editor.edit_link_span(block, range, text_arg, url_arg, cx);
            } else {
                editor.set_link(url_arg, cx);
            }
        });
        self.defer_focus_visual(window, cx);
        cx.notify();
    }

    pub(super) fn remove_editing_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.link_edit.take() else {
            return;
        };
        self.visual_editor.update(cx, |editor, cx| {
            if let Some((block, range)) = session.span {
                editor.edit_link_span(block, range, None, None, cx);
            } else {
                editor.set_link(None, cx);
            }
        });
        self.defer_focus_visual(window, cx);
        cx.notify();
    }

    pub(super) fn close_link_edit(
        &mut self,
        restore_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.link_edit.take().is_some() {
            if restore_focus {
                self.defer_focus_visual(window, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn render_link_hover_popover(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.source || self.link_edit.is_some() {
            return None;
        }
        let state = self.link_hover.as_ref()?;
        let palette = crate::theme::palette();
        let is_internal = matches!(state.target, LinkHoverTarget::InternalMarkdown { .. });
        let card_w = if is_internal { px(420.) } else { px(420.) };
        let est_h = if is_internal { px(360.) } else { px(68.) };

        let rel_x = (state.info.bounds.origin.x - pane_origin.x)
            .max(px(16.))
            .min((pane_size.width - card_w - px(16.)).max(px(16.)));
        let below_y = state.info.bounds.bottom() - pane_origin.y;
        let above_y = state.info.bounds.top() - pane_origin.y - est_h;
        let place_above = below_y + est_h + px(12.) > pane_size.height && above_y >= px(12.);
        let top_y = if place_above {
            above_y.max(px(12.))
        } else {
            below_y.max(px(8.))
        };
        let direction = if place_above {
            crate::ui::PopoverDirection::Up
        } else {
            crate::ui::PopoverDirection::Down
        };

        let info_for_edit = state.info.clone();
        let url_for_copy = state.info.url.to_string();
        let url_for_open = state.info.url.to_string();
        let copied = state.copied;

        let icon_btn = |id: &'static str,
                        icon_name: IconName,
                        active: bool,
                        tooltip_label: &'static str| {
            let color = if active {
                gpui_kit::rgb(palette.accent)
            } else {
                gpui_kit::rgb(palette.muted)
            };
            div()
                .id(id)
                .size(px(26.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .text_color(color)
                .hover(move |s| {
                    s.bg(gpui_kit::rgb(palette.hover))
                        .text_color(gpui_kit::rgb(palette.text))
                })
                .tooltip(move |window, cx| crate::ui::tooltip(tooltip_label, window, cx))
                .child(crate::ui::icon(icon_name).size(px(14.)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
        };

        let copy_btn = icon_btn(
            "md-link-hover-copy",
            if copied { IconName::Check } else { IconName::Copy },
            copied,
            if copied {
                crate::i18n::markdown::LINK_COPIED.get()
            } else {
                crate::i18n::markdown::LINK_COPY_URL.get()
            },
        )
        .on_click(cx.listener(move |pane, _, _, cx| {
            pane.copy_hovered_link(url_for_copy.clone(), cx);
        }));

        let edit_btn = icon_btn(
            "md-link-hover-edit",
            IconName::PencilLine,
            false,
            crate::i18n::markdown::LINK_EDIT.get(),
        )
        .on_click(cx.listener(move |pane, _, window, cx| {
            pane.open_link_edit_for_info(info_for_edit.clone(), window, cx);
        }));

        let open_btn = icon_btn(
            "md-link-hover-open",
            IconName::ExternalLink,
            false,
            crate::i18n::markdown::LINK_OPEN.get(),
        )
        .on_click(cx.listener(move |pane, _, window, cx| {
            pane.dismiss_link_hover(cx);
            pane.handle_link_click(&url_for_open, window, cx);
        }));

        let card = match &state.target {
            LinkHoverTarget::InternalMarkdown {
                title,
                anchor,
                body,
                truncated,
            } => {
                let open_url_title = state.info.url.to_string();
                let body_el = if body.is_empty() {
                    div()
                        .py_4()
                        .text_xs()
                        .text_color(gpui_kit::rgb(palette.muted))
                        .child(crate::i18n::markdown::LINK_PREVIEW_EMPTY.get())
                        .into_any_element()
                } else {
                    let normalized = markdown_editor::normalize_math(body);
                    let style = link_preview_markdown_style(cx);
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(13.))
                        .line_height(relative(1.6))
                        .text_color(gpui_kit::rgb(palette.text))
                        .child(
                            TextView::markdown("md-link-preview-md", normalized)
                                .selectable(false)
                                .markdown_extensions(self.extensions.clone())
                                .style(style)
                                .text_size(px(13.)),
                        )
                        .when(*truncated, |el| {
                            el.child(
                                div()
                                    .pt_2()
                                    .text_xs()
                                    .text_color(gpui_kit::rgb(palette.muted))
                                    .child("…"),
                            )
                        })
                        .into_any_element()
                };

                let card_bg: Hsla = gpui_kit::rgb(palette.surface).into();
                crate::ui::popover_card("md-link-preview-card")
                    .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                        pane.set_link_card_hovered(*hovered, cx);
                    }))
                    .w(card_w)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .border_b_1()
                            .border_color(gpui_kit::rgb(palette.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .id("md-link-preview-title")
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .cursor_pointer()
                                    .text_color(gpui_kit::rgb(palette.text))
                                    .hover(move |s| s.text_color(gpui_kit::rgb(palette.accent)))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |pane, _, window, cx| {
                                        pane.dismiss_link_hover(cx);
                                        pane.handle_link_click(&open_url_title, window, cx);
                                    }))
                                    .child(
                                        crate::ui::icon(IconName::FileText)
                                            .size(px(14.))
                                            .text_color(gpui_kit::rgb(palette.muted)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_sm()
                                            .font_medium()
                                            .truncate()
                                            .child(title.clone()),
                                    )
                                    .when_some(anchor.as_ref(), |row, frag| {
                                        row.child(
                                            div()
                                                .max_w(px(120.))
                                                .px_1p5()
                                                .py(px(1.))
                                                .rounded(px(4.))
                                                .bg(gpui_kit::rgb(palette.hover))
                                                .text_xs()
                                                .text_color(gpui_kit::rgb(palette.muted))
                                                .truncate()
                                                .child(format!("#{frag}")),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_0p5()
                                    .child(copy_btn)
                                    .child(edit_btn)
                                    .child(open_btn),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .child(
                                div()
                                    .id("md-link-preview-scroll")
                                    .w_full()
                                    .max_h(px(300.))
                                    .overflow_y_scroll()
                                    .track_scroll(&self.link_preview_scroll)
                                    .px_3p5()
                                    .py_3()
                                    .child(body_el),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .bottom_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(20.))
                                    .bg(gpui::linear_gradient(
                                        0.,
                                        gpui::linear_color_stop(card_bg.alpha(0.92), 0.),
                                        gpui::linear_color_stop(card_bg.alpha(0.), 1.),
                                    )),
                            ),
                    )
                    .into_any_element()
            }
            LinkHoverTarget::External
            | LinkHoverTarget::LocalOther { .. }
            | LinkHoverTarget::SameDocAnchor => {
                let (leading_icon, missing_badge) = match &state.target {
                    LinkHoverTarget::LocalOther { exists } => (IconName::FileText, !exists),
                    _ => (IconName::Link, false),
                };
                let display_url = state.info.url.to_string();
                crate::ui::popover_card("md-link-hover-card")
                    .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                        pane.set_link_card_hovered(*hovered, cx);
                    }))
                    .max_w(card_w)
                    .px_3()
                    .py_2()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .pt(px(2.))
                            .flex_shrink_0()
                            .text_color(gpui_kit::rgb(palette.muted))
                            .child(crate::ui::icon(leading_icon).size(px(14.))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .max_w(px(290.))
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .w_full()
                                    .text_xs()
                                    .line_height(relative(1.45))
                                    .text_color(gpui_kit::rgb(palette.text))
                                    .whitespace_normal()
                                    .child(display_url),
                            )
                            .when(missing_badge, |col| {
                                col.child(
                                    div()
                                        .text_xs()
                                        .text_color(gpui_kit::rgb(palette.danger))
                                        .child(crate::i18n::markdown::LINK_TARGET_MISSING.get()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .flex_shrink_0()
                            .child(copy_btn)
                            .child(edit_btn)
                            .child(open_btn),
                    )
                    .into_any_element()
            }
        };

        let anchor_bottom = (pane_size.height - (state.info.bounds.top() - pane_origin.y))
            .max(px(8.));
        // Include a 4px vertical hover bridge so moving the cursor from the link into
        // the popover stays continuously inside the hotzone without flicker.
        let bridge_wrapper = div()
            .id("md-link-hover-bridge")
            .absolute()
            .left(rel_x)
            .when(!place_above, |el| el.top(top_y).pt(px(4.)))
            .when(place_above, |el| el.bottom(anchor_bottom).pb(px(4.)))
            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                pane.set_link_bridge_hovered(*hovered, cx);
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(crate::ui::popover_enter(
                div().child(card),
                "md-link-hover-enter",
                direction,
            ));

        Some(deferred(bridge_wrapper).into_any_element())
    }

    pub(super) fn render_link_edit_popover(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.source {
            return None;
        }
        let session = self.link_edit.as_ref()?;
        let palette = crate::theme::palette();
        let card_w = px(340.);
        let est_h = px(208.);

        let rel_x = (session.anchor_bounds.origin.x - pane_origin.x)
            .max(px(16.))
            .min((pane_size.width - card_w - px(16.)).max(px(16.)));
        let below_y = session.anchor_bounds.bottom() - pane_origin.y + px(6.);
        let above_y = session.anchor_bounds.top() - pane_origin.y - est_h - px(6.);
        let place_above = below_y + est_h + px(12.) > pane_size.height && above_y >= px(12.);
        let top_y = if place_above {
            above_y.max(px(12.))
        } else {
            below_y.max(px(12.))
        };
        let direction = if place_above {
            crate::ui::PopoverDirection::Up
        } else {
            crate::ui::PopoverDirection::Down
        };

        let is_existing = session.is_existing_link;
        let card = crate::ui::popover_card("md-link-edit-card")
            .w(card_w)
            .p_3()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(gpui_kit::rgb(palette.muted))
                            .child(crate::i18n::markdown::LINK_URL_LABEL.get()),
                    )
                    .child(crate::ui::TextField::new(&self.link_input).compact()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(gpui_kit::rgb(palette.muted))
                            .child(crate::i18n::markdown::LINK_TEXT_LABEL.get()),
                    )
                    .child(crate::ui::TextField::new(&self.link_text_input).compact()),
            )
            .child(
                div()
                    .pt_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(if is_existing {
                        div()
                            .id("md-link-edit-remove")
                            .px_1p5()
                            .py_1()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(gpui_kit::rgb(palette.muted))
                            .hover(move |s| {
                                s.bg(gpui_kit::rgb(palette.hover))
                                    .text_color(gpui_kit::rgb(palette.danger))
                            })
                            .child(crate::i18n::markdown::LINK_REMOVE.get())
                            .on_click(cx.listener(|pane, _, window, cx| {
                                pane.remove_editing_link(window, cx);
                            }))
                            .into_any_element()
                    } else {
                        div().into_any_element()
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                crate::ui::button_secondary(
                                    "md-link-edit-cancel",
                                    crate::i18n::common::CANCEL.get(),
                                )
                                .on_click(cx.listener(|pane, _, window, cx| {
                                    pane.close_link_edit(true, window, cx);
                                })),
                            )
                            .child(
                                crate::ui::button_primary(
                                    "md-link-edit-save",
                                    crate::i18n::common::SAVE.get(),
                                )
                                .on_click(cx.listener(|pane, _, window, cx| {
                                    pane.apply_link_edit(window, cx);
                                })),
                            ),
                    ),
            );

        Some(
            deferred(
                div()
                    .id("md-link-edit-overlay")
                    .absolute()
                    .left(rel_x)
                    .top(top_y)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(crate::ui::popover_enter(
                        card,
                        "md-link-edit-pop",
                        direction,
                    )),
            )
            .into_any_element(),
        )
    }
}

fn truncate_preview_markdown(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    // Prefer ending at a clean line break so headings/code fences aren't cut mid-line.
    if let Some(nl) = text[..end].rfind('\n')
        && nl > max_bytes / 2
    {
        end = nl;
    }
    (text[..end].trim_end().to_owned(), true)
}

fn link_preview_markdown_style(cx: &App) -> gpui_kit::base::text::TextViewStyle {
    let palette = crate::theme::palette();
    let base = gpui_kit::base::text::TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx));
    let code_bg = gpui_kit::rgb(palette.code_background);
    base.with_paragraph_gap(rems(0.55))
        .with_heading(|level| {
            let size = match level {
                1 => px(17.),
                2 => px(15.5),
                3 => px(14.),
                _ => px(13.),
            };
            gpui::StyleRefinement::default()
                .text_size(size)
                .font_weight(FontWeight::SEMIBOLD)
        })
        .with_inline_code_style(
            gpui::StyleRefinement::default()
                .text_size(px(12.))
                .bg(code_bg),
        )
        .with_code_block(
            gpui::StyleRefinement::default()
                .text_size(px(12.))
                .rounded(px(6.))
                .bg(code_bg),
        )
        .with_table(crate::ui::markdown_table_style())
}

#[cfg(test)]
mod tests {
    use super::truncate_preview_markdown;

    #[test]
    fn truncate_preview_markdown_respects_utf8_and_line_breaks() {
        let short = "你好\n世界";
        assert_eq!(truncate_preview_markdown(short, 64), (short.to_owned(), false));

        let long = "第一行内容\n第二行内容\n第三行非常长的内容";
        let (cut, truncated) = truncate_preview_markdown(long, 32);
        assert!(truncated);
        assert_eq!(cut, "第一行内容\n第二行内容");
    }

    #[test]
    fn edit_link_span_updates_text_url_and_unlinks_in_single_undo_steps() {
        let mut editor = markdown_editor::BlockEditorModel::from_markdown(
            "查看 [旧名称](https://old.example.com) 文档",
            super::MarkdownExtensions::default(),
        )
        .unwrap();
        let block = editor.document().leaves().next().unwrap().id();
        let start = "查看 ".len();
        let end = start + "旧名称".len();

        assert!(editor.edit_link_span(
            block,
            start..end,
            Some("新名称"),
            Some("https://new.example.com/path"),
        ));
        assert_eq!(
            editor.source(),
            "查看 [新名称](https://new.example.com/path) 文档"
        );

        let new_end = start + "新名称".len();
        assert!(editor.edit_link_span(block, start..new_end, None, None));
        assert_eq!(editor.source(), "查看 新名称 文档");

        assert!(editor.undo());
        assert_eq!(
            editor.source(),
            "查看 [新名称](https://new.example.com/path) 文档"
        );
        assert!(editor.undo());
        assert_eq!(
            editor.source(),
            "查看 [旧名称](https://old.example.com) 文档"
        );
    }
}
