//! Hover preview popovers triggered strictly from the top-right action icon on:
//! - `NoteCard` (rich Markdown + LaTeX excerpt popover, or compact document pill)
//! - `LinkCard` & `ElementLink::External` (Excalidraw-style high-contrast dark URL pill)
//! - `ElementLink::Document` (excerpt preview or compact document pill)

use std::path::Path;
use std::time::{Duration, Instant};

use folio_canvas::{ElementId, ElementKind, ElementLink, KnowledgeAnchor, WPoint};
use gpui::{Hsla, MouseButton, ScrollEvent, canvas, linear_color_stop, linear_gradient, point};
use gpui_kit::{
    assets::IconName,
    base::{TextView, TextViewStyle},
    prelude::FluentBuilder,
    *,
};

use crate::i18n::canvas as i18n_canvas;
use crate::theme::palette as active_palette;
use crate::ui::{InPlaceSwap, RADIUS, SPACING, SafeTriangle};

use super::{CanvasEvent, CanvasPane};

pub(super) struct ExcerptPreviewState {
    pub(super) element_id: ElementId,
    pub(super) open: bool,
    pub(super) presence: crate::ui::MotionPresence,
    pub(super) trigger_hovered: bool,
    pub(super) card_hovered: bool,
    pub(super) copied: bool,
    pub(super) scroll: ScrollHandle,
}

impl CanvasPane {
    fn is_rich_excerpt_preview(&self, element_id: ElementId) -> bool {
        let Some(el) = self.scene.get(element_id) else {
            return false;
        };
        match &el.kind {
            ElementKind::LinkCard { .. } => false,
            ElementKind::NoteCard { anchor, .. } => anchor.excerpt_text().is_some(),
            _ => matches!(
                &el.link,
                Some(ElementLink::Document { anchor }) if anchor.excerpt_text().is_some()
            ),
        }
    }

    fn preview_open_delay_ms(&self, element_id: ElementId) -> u64 {
        if self.is_rich_excerpt_preview(element_id) {
            folio_ui::PREVIEW_OPEN_DELAY_MS
        } else {
            folio_ui::CARD_OPEN_DELAY_MS
        }
    }

    fn preview_leave_grace_ms(&self, element_id: ElementId) -> u64 {
        if self.is_rich_excerpt_preview(element_id) {
            folio_ui::PREVIEW_LEAVE_GRACE_MS
        } else {
            folio_ui::CARD_LEAVE_GRACE_MS
        }
    }

    pub(super) fn normalized_excerpt_markdown(&self, raw: &str) -> SharedString {
        let mut cache = self.normalized_md_cache.borrow_mut();
        if let Some(cached) = cache.get(raw) {
            return cached.clone();
        }
        let normalized = SharedString::from(markdown_editor::normalize_math(raw));
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(raw.to_owned(), normalized.clone());
        normalized
    }

    pub(super) fn open_excerpt_preview(&mut self, element_id: ElementId, cx: &mut Context<Self>) {
        self.excerpt_preview_safe_triangle = None;
        if let Some(state) = &mut self.excerpt_preview {
            if state.element_id == element_id {
                state.open = true;
                state.trigger_hovered = true;
                self.excerpt_preview_clock.cancel();
                cx.notify();
                return;
            }
            if state.open {
                // In-place swap: keep existing presence open, crossfade & slide to new target.
                if let Some(prev) = self.excerpt_preview_last_origin {
                    self.excerpt_preview_swap =
                        Some(InPlaceSwap::start(prev, prev, Instant::now()));
                }
                state.element_id = element_id;
                state.open = true;
                state.trigger_hovered = true;
                state.card_hovered = false;
                state.copied = false;
                state.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
                return;
            }
        }
        self.excerpt_preview_swap = None;
        self.excerpt_preview = Some(ExcerptPreviewState {
            element_id,
            open: true,
            presence: crate::ui::MotionPresence::default(),
            trigger_hovered: true,
            card_hovered: false,
            copied: false,
            scroll: ScrollHandle::new(),
        });
        cx.notify();
    }

    pub(super) fn set_excerpt_trigger_hovered(
        &mut self,
        element_id: ElementId,
        hovered: bool,
        instant: bool,
        cx: &mut Context<Self>,
    ) {
        if hovered {
            // Re-entering the active preview's own trigger cancels leave grace immediately.
            if let Some(state) = &mut self.excerpt_preview
                && state.element_id == element_id
                && state.open
            {
                state.trigger_hovered = true;
                self.excerpt_preview_pending = None;
                self.excerpt_preview_safe_triangle = None;
                self.excerpt_preview_clock.cancel();
                cx.notify();
                return;
            }

            let is_open = self.excerpt_preview.as_ref().is_some_and(|s| s.open);

            // Protect diagonal movement toward the open preview panel via safe triangle.
            if is_open
                && let (Some(tri), Some(pos)) =
                    (self.excerpt_preview_safe_triangle, self.last_mouse_pos)
                && tri.protects(pos, self.pointer_velocity.last_position())
            {
                return;
            }

            if instant {
                self.excerpt_preview_clock.cancel();
                self.excerpt_preview_pending = None;
                self.open_excerpt_preview(element_id, cx);
                return;
            }

            self.excerpt_preview_pending = Some(element_id);

            if is_open {
                let dwell = self.pointer_velocity.swap_dwell_ms(Instant::now());
                self.schedule_excerpt_preview_swap(element_id, dwell, cx);
            } else {
                let delay = self.preview_open_delay_ms(element_id);
                self.excerpt_preview_clock.arm(|token| {
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(delay))
                            .await;
                        let _ = this.update(cx, |pane, cx| {
                            if !pane.excerpt_preview_clock.is_current(token) {
                                return;
                            }
                            if pane.excerpt_preview_pending != Some(element_id)
                                || !pane.can_open_hover_preview()
                            {
                                return;
                            }
                            pane.excerpt_preview_pending = None;
                            pane.open_excerpt_preview(element_id, cx);
                        });
                    })
                });
            }
            return;
        }

        if self.excerpt_preview_pending == Some(element_id) {
            self.excerpt_preview_pending = None;
            if self.excerpt_preview.as_ref().is_none_or(|s| !s.open) {
                self.excerpt_preview_clock.cancel();
            }
        }
        if let Some(state) = &mut self.excerpt_preview
            && state.element_id == element_id
        {
            state.trigger_hovered = false;
            if state.open && !state.card_hovered {
                if let (Some(pos), Some(bounds)) =
                    (self.last_mouse_pos, self.excerpt_preview_bounds.get())
                {
                    self.excerpt_preview_safe_triangle =
                        SafeTriangle::from_panel(pos, bounds, 12.0);
                }
                self.schedule_excerpt_preview_dismiss(cx);
            }
        }
    }

    pub(super) fn flush_pending_excerpt_preview(&mut self, cx: &mut Context<Self>) {
        let Some(element_id) = self.excerpt_preview_pending else {
            return;
        };
        if !self.can_open_hover_preview() {
            return;
        }
        self.excerpt_preview_clock.cancel();
        self.excerpt_preview_pending = None;
        self.open_excerpt_preview(element_id, cx);
    }

    fn schedule_excerpt_preview_swap(
        &mut self,
        element_id: ElementId,
        dwell_ms: u64,
        cx: &mut Context<Self>,
    ) {
        self.excerpt_preview_clock.arm(|token| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(dwell_ms))
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    if !pane.excerpt_preview_clock.is_current(token) {
                        return;
                    }
                    if pane.excerpt_preview_pending != Some(element_id)
                        || !pane.can_open_hover_preview()
                    {
                        return;
                    }
                    if pane.excerpt_preview.as_ref().is_some_and(|s| s.card_hovered) {
                        pane.excerpt_preview_pending = None;
                        return;
                    }
                    if pane.pointer_velocity.is_fast(Instant::now()) {
                        pane.schedule_excerpt_preview_swap(
                            element_id,
                            folio_ui::SWAP_SLOW_DWELL_MS,
                            cx,
                        );
                        return;
                    }
                    pane.excerpt_preview_pending = None;
                    pane.open_excerpt_preview(element_id, cx);
                });
            })
        });
    }

    pub(super) fn set_excerpt_card_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.excerpt_preview {
            state.card_hovered = hovered;
            if hovered {
                state.open = true;
                self.excerpt_preview_safe_triangle = None;
                self.excerpt_preview_pending = None;
                self.excerpt_preview_clock.cancel();
            } else if state.open && !state.trigger_hovered {
                self.schedule_excerpt_preview_dismiss(cx);
            }
            cx.notify();
        }
    }

    fn schedule_excerpt_preview_dismiss(&mut self, cx: &mut Context<Self>) {
        let Some(element_id) = self.excerpt_preview.as_ref().map(|s| s.element_id) else {
            return;
        };
        let grace_ms = self.preview_leave_grace_ms(element_id);
        self.excerpt_preview_clock.arm(|token| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(grace_ms))
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    if !pane.excerpt_preview_clock.is_current(token) {
                        return;
                    }
                    let still_protected = pane.excerpt_preview_safe_triangle.is_some_and(|tri| {
                        pane.last_mouse_pos.is_some_and(|pos| {
                            tri.protects(pos, pane.pointer_velocity.last_position())
                        })
                    });
                    if still_protected {
                        pane.excerpt_preview_safe_triangle = None;
                        pane.schedule_excerpt_preview_dismiss(cx);
                        return;
                    }
                    pane.excerpt_preview_safe_triangle = None;
                    if let Some(state) = &mut pane.excerpt_preview
                        && state.element_id == element_id
                        && state.open
                        && !state.trigger_hovered
                        && !state.card_hovered
                    {
                        state.open = false;
                        cx.notify();
                    }
                });
            })
        });
    }

    pub(super) fn dismiss_excerpt_preview(&mut self, cx: &mut Context<Self>) {
        self.excerpt_preview_clock.cancel();
        self.excerpt_preview_pending = None;
        self.excerpt_preview_safe_triangle = None;
        self.excerpt_preview_swap = None;
        if let Some(state) = &mut self.excerpt_preview
            && state.open
        {
            state.open = false;
            state.trigger_hovered = false;
            state.card_hovered = false;
            cx.notify();
        }
    }

    pub(super) fn render_excerpt_preview_popover(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (open, element_id) = {
            let state = self.excerpt_preview.as_ref()?;
            (state.open, state.element_id)
        };
        if !self.excerpt_preview.as_ref()?.presence.should_render(open) {
            self.excerpt_preview = None;
            self.excerpt_preview_bounds.set(None);
            return None;
        }
        let is_rich = self.is_rich_excerpt_preview(element_id);
        let spec = if is_rich {
            crate::ui::motion::HOVER_PREVIEW
        } else {
            crate::ui::motion::HOVER_CARD
        };
        let reduce_motion = cx.reduce_motion();
        let sample = crate::ui::sample_presence(
            &mut self.excerpt_preview.as_mut()?.presence,
            open,
            spec,
            window,
        );
        if !open && !sample.active && sample.raw <= 0.0 {
            self.excerpt_preview = None;
            self.excerpt_preview_bounds.set(None);
            return None;
        }
        let (copied, scroll) = {
            let state = self.excerpt_preview.as_ref()?;
            (state.copied, state.scroll.clone())
        };
        let el = self.scene.get(element_id)?.clone();

        // 1. External URL pill (LinkCard or ElementLink::External) -> Excalidraw-style dark card.
        let external_url = match &el.kind {
            ElementKind::LinkCard { url, .. } => Some(url.clone()),
            _ => el
                .link
                .as_ref()
                .and_then(|l| l.external_url())
                .map(str::to_owned),
        };
        if let Some(url) = external_url {
            return Some(self.render_external_url_pill(&el, url, sample, reduce_motion, window, cx));
        }

        // 2. Document anchor (NoteCard or ElementLink::Document).
        let (anchor, note, file) = match &el.kind {
            ElementKind::NoteCard { anchor, note, file } => {
                (anchor.clone(), note.clone(), file.clone())
            }
            _ => match &el.link {
                Some(ElementLink::Document { anchor }) => (
                    anchor.clone(),
                    None,
                    Some(anchor.target_path().to_owned()),
                ),
                _ => return None,
            },
        };

        let Some(excerpt) = anchor.excerpt_text().map(str::to_owned) else {
            return Some(self.render_document_pill(&el, &anchor, file, sample, reduce_motion, window, cx));
        };

        let user_note = note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let normalized = self.normalized_excerpt_markdown(&excerpt);
        let palette = active_palette();

        let viewport = self.viewport_bounds.get();
        let top_left = self.camera.world_to_screen(
            WPoint::new(el.bounds.x, el.bounds.y),
            point(px(0.0), px(0.0)),
        );
        let lx = f32::from(top_left.x);
        let ly = f32::from(top_left.y);
        let lw = f32::from(self.camera.scale(el.bounds.w));
        let vw = f32::from(viewport.size.width);
        let vh = f32::from(viewport.size.height);
        let card_w = (vw - 24.0).clamp(0.0, 480.0);
        let body_h = (vh - 24.0 - 42.0).clamp(0.0, 360.0);

        let gap = 10.0;
        let (pop_left, preview_direction) = if lx + lw + gap + card_w <= vw - 12.0 {
            (lx + lw + gap, crate::ui::PopoverDirection::Right)
        } else if lx - gap - card_w >= 12.0 {
            (lx - gap - card_w, crate::ui::PopoverDirection::Left)
        } else {
            (
                ((lx + lw * 0.5) - card_w * 0.5).clamp(12.0, (vw - card_w - 12.0).max(12.0)),
                crate::ui::PopoverDirection::Down,
            )
        };
        let pop_top = ly.clamp(12.0, (vh - body_h - 42.0 - 12.0).max(12.0));

        let source_title = {
            let name = Path::new(anchor.target_path())
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| anchor.target_path().to_owned());
            match &anchor {
                KnowledgeAnchor::PdfAnnotation { page, .. }
                | KnowledgeAnchor::PdfPage { page, .. } => format!("{name} · P.{page}"),
                _ => name,
            }
        };
        let jump_anchor = Some(anchor.clone());
        let jump_file = file;
        let jump_subpath = anchor.to_subpath();

        let card_bg: Hsla = palette.elevated_surface().into();
        let hairline_border: Hsla = if palette.is_dark() {
            gpui::rgba(0xffffff16).into()
        } else {
            gpui::rgba(0x00000012).into()
        };
        let divider_color: Hsla = Hsla::from(gpui_kit::rgb(palette.divider)).alpha(0.48);
        let ambient_shadow = palette.modal_shadow();

        let offset_y = f32::from(scroll.offset().y);
        let max_y = f32::from(scroll.max_offset().y).max(0.0);
        let top_alpha = ((-offset_y - 4.0) / 20.0).clamp(0.0, 1.0);
        let bottom_alpha = if max_y > 1.0 {
            (((max_y + offset_y) - 4.0) / 24.0).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let body_size = px(14.0);
        let style = canvas_excerpt_markdown_style(body_size, cx);
        let excerpt_for_copy = excerpt;
        let jump_anchor_btn = jump_anchor.clone();
        let jump_file_btn = jump_file.clone();
        let jump_subpath_btn = jump_subpath.clone();

        let icon_btn = |id: &'static str, icon_name: IconName, active: bool| {
            let color = if active {
                gpui_kit::rgb(palette.accent)
            } else {
                gpui_kit::rgb(palette.muted)
            };
            div()
                .id(id)
                .w(px(26.))
                .h(px(26.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(RADIUS.chip)
                .cursor_pointer()
                .text_color(color)
                .hover(move |s| {
                    s.bg(gpui_kit::rgb(palette.hover))
                        .text_color(gpui_kit::rgb(palette.text))
                })
                .child(crate::ui::icon(icon_name).size(px(13.)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };

        let copy_btn = icon_btn(
            "canvas-excerpt-preview-copy",
            if copied { IconName::Check } else { IconName::Copy },
            copied,
        )
        .on_click(cx.listener(move |pane, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(excerpt_for_copy.clone()));
            if let Some(state) = &mut pane.excerpt_preview {
                state.copied = true;
            }
            cx.notify();
        }));

        let open_btn = icon_btn("canvas-excerpt-preview-open", IconName::ExternalLink, false)
            .on_click(cx.listener(move |pane, _, _, cx| {
                pane.dismiss_excerpt_preview(cx);
                cx.emit(CanvasEvent::JumpToAnchor {
                    anchor: jump_anchor_btn.clone(),
                    fallback_file: jump_file_btn.clone(),
                    fallback_subpath: jump_subpath_btn.clone(),
                });
            }));

        let close_btn = icon_btn("canvas-excerpt-preview-close", IconName::Close, false)
            .on_click(cx.listener(|pane, _, _, cx| {
                pane.dismiss_excerpt_preview(cx);
            }));

        let popover_card = div()
            .id("canvas-excerpt-preview-card")
            .w(px(card_w))
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(hairline_border)
            .shadow(ambient_shadow)
            .text_color(gpui_kit::rgb(palette.text))
            .rounded(RADIUS.card)
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(SPACING.inset_surface)
                    .py(SPACING.stack)
                    .border_b_1()
                    .border_color(divider_color)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .id("canvas-excerpt-preview-title")
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .text_color(gpui_kit::rgb(palette.muted))
                            .hover(move |s| s.text_color(gpui_kit::rgb(palette.accent)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |pane, _, _, cx| {
                                pane.dismiss_excerpt_preview(cx);
                                cx.emit(CanvasEvent::JumpToAnchor {
                                    anchor: jump_anchor.clone(),
                                    fallback_file: jump_file.clone(),
                                    fallback_subpath: jump_subpath.clone(),
                                });
                            }))
                            .child(
                                crate::ui::icon(IconName::FileText)
                                    .size(px(13.))
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(13.))
                                    .truncate()
                                    .child(source_title),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .child(copy_btn)
                            .child(open_btn)
                            .child(close_btn),
                    ),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(
                        div()
                            .id("canvas-excerpt-preview-scroll")
                            .w_full()
                            .max_h(px(body_h))
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| {
                                cx.notify();
                            }))
                            .pl(SPACING.group)
                            .pr(SPACING.group)
                            .pt(SPACING.inset_surface)
                            .pb(SPACING.group)
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline)
                            .when_some(user_note, |el, note| {
                                el.child(
                                    div()
                                        .pb(SPACING.stack_tight)
                                        .border_b_1()
                                        .border_color(divider_color)
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(gpui_kit::rgb(palette.text))
                                        .child(note),
                                )
                            })
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_size(body_size)
                                    .line_height(relative(1.68))
                                    .text_color(gpui_kit::rgb(palette.text))
                                    .child(
                                        TextView::markdown(
                                            SharedString::from(format!(
                                                "canvas-excerpt-popover-md-{element_id}"
                                            )),
                                            normalized,
                                        )
                                        .selectable(true)
                                        .markdown_extensions(self.md_extensions.clone())
                                        .style(style)
                                        .text_size(body_size),
                                    ),
                            ),
                    )
                    .child(crate::ui::scrollbar_vertical(&scroll))
                    .when(top_alpha > 0.01, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right(px(8.))
                                .h(px(22.))
                                .bg(linear_gradient(
                                    180.,
                                    linear_color_stop(card_bg.alpha(top_alpha), 0.),
                                    linear_color_stop(card_bg.alpha(0.), 1.),
                                )),
                        )
                    })
                    .when(bottom_alpha > 0.01, |el| {
                        el.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .right(px(8.))
                                .h(px(26.))
                                .bg(linear_gradient(
                                    0.,
                                    linear_color_stop(card_bg.alpha(bottom_alpha), 0.),
                                    linear_color_stop(card_bg.alpha(0.), 1.),
                                )),
                        )
                    }),
            );

        // Cover the 10px gap between trigger card and preview panel with an invisible
        // full-height bridge wrapper; occlude ONLY on this outer bridge wrapper so
        // GPUI's hit-testing keeps `on_hover` continuous across both gap and card.
        let bridge_left = match preview_direction {
            crate::ui::PopoverDirection::Right => pop_left - gap,
            _ => pop_left,
        };
        let target_origin = point(px(bridge_left), px(pop_top));
        self.excerpt_preview_last_origin = Some(target_origin);
        let (eff_x, eff_y, swap_opacity) = if let Some(mut swap) = self.excerpt_preview_swap {
            swap.retarget(target_origin);
            let (pos, op, active) = swap.sample(Instant::now(), reduce_motion);
            if active {
                window.request_animation_frame();
                self.excerpt_preview_swap = Some(swap);
                (pos.x, pos.y, op)
            } else {
                self.excerpt_preview_swap = None;
                (target_origin.x, target_origin.y, 1.0)
            }
        } else {
            (target_origin.x, target_origin.y, 1.0)
        };
        let mut posed_sample = sample;
        posed_sample.opacity = (sample.opacity * swap_opacity).clamp(0.0, 1.0);
        let bounds_cell = self.excerpt_preview_bounds.clone();

        Some(
            div()
                .id("canvas-excerpt-preview-bridge")
                .absolute()
                .left(eff_x)
                .top(eff_y)
                .when(
                    preview_direction == crate::ui::PopoverDirection::Right,
                    |el| el.pl(px(gap)),
                )
                .when(
                    preview_direction == crate::ui::PopoverDirection::Left,
                    |el| el.pr(px(gap)),
                )
                .when(
                    preview_direction == crate::ui::PopoverDirection::Down,
                    |el| el.pt(px(gap)),
                )
                .occlude()
                .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                    pane.set_excerpt_card_hovered(*hovered, cx);
                }))
                .child(crate::ui::popover_pose_motion(
                    div()
                        .relative()
                        .child(popover_card)
                        .child(
                            canvas(
                                move |bounds, _, _| {
                                    bounds_cell.set(Some(bounds));
                                },
                                |_, (), _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        ),
                    preview_direction,
                    8.0,
                    posed_sample,
                    reduce_motion,
                ))
                .into_any_element(),
        )
    }

    /// Excalidraw-style crisp dark URL pill hovering above the top-right link icon (Card).
    fn render_external_url_pill(
        &mut self,
        el: &folio_canvas::Element,
        url: String,
        sample: crate::ui::MotionSample,
        reduce_motion: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let viewport = self.viewport_bounds.get();
        let vw = f32::from(viewport.size.width).max(200.0);
        let top_right = self.camera.world_to_screen(
            WPoint::new(el.bounds.right(), el.bounds.y),
            point(px(0.0), px(0.0)),
        );
        let est_w = (url.chars().count() as f32 * 7.2 + 28.0).clamp(140.0, 420.0);
        let left = (f32::from(top_right.x) - est_w * 0.5).clamp(12.0, (vw - est_w - 12.0).max(12.0));
        let top = (f32::from(top_right.y) - 42.0).max(12.0);
        let url_click = url.clone();

        let target_origin = point(px(left), px(top));
        self.excerpt_preview_last_origin = Some(target_origin);
        let (eff_x, eff_y, swap_opacity) = if let Some(mut swap) = self.excerpt_preview_swap {
            swap.retarget(target_origin);
            let (pos, op, active) = swap.sample(Instant::now(), reduce_motion);
            if active {
                window.request_animation_frame();
                self.excerpt_preview_swap = Some(swap);
                (pos.x, pos.y, op)
            } else {
                self.excerpt_preview_swap = None;
                (target_origin.x, target_origin.y, 1.0)
            }
        } else {
            (target_origin.x, target_origin.y, 1.0)
        };
        let mut posed_sample = sample;
        posed_sample.opacity = (sample.opacity * swap_opacity).clamp(0.0, 1.0);
        let bounds_cell = self.excerpt_preview_bounds.clone();

        let pill = div()
            .id("canvas-link-url-pill")
            .max_w(px(420.))
            .px(px(12.))
            .py(px(6.))
            .rounded(RADIUS.control)
            .bg(gpui::rgba(0x111111f2))
            .border_1()
            .border_color(gpui::rgba(0xffffff22))
            .shadow_md()
            .text_size(px(12.5))
            .text_color(gpui::rgba(0xffffffff))
            .cursor_pointer()
            .truncate()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |pane, _, _, cx| {
                pane.dismiss_excerpt_preview(cx);
                cx.emit(CanvasEvent::OpenExternalUrl(url_click.clone()));
            }))
            .child(url);

        // Full-width bottom bridge reaches down to the top-right trigger icon.
        div()
            .id("canvas-link-url-bridge")
            .absolute()
            .left(eff_x)
            .top(eff_y)
            .pb(px(16.))
            .occlude()
            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                pane.set_excerpt_card_hovered(*hovered, cx);
            }))
            .child(crate::ui::popover_pose_motion(
                div()
                    .relative()
                    .child(pill)
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                bounds_cell.set(Some(bounds));
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    ),
                crate::ui::PopoverDirection::Up,
                4.0,
                posed_sample,
                reduce_motion,
            ))
            .into_any_element()
    }

    /// Compact elevated document pill when hovering top-right icon of a file-level document link / NoteCard (Card).
    fn render_document_pill(
        &mut self,
        el: &folio_canvas::Element,
        anchor: &KnowledgeAnchor,
        file: Option<String>,
        sample: crate::ui::MotionSample,
        reduce_motion: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let viewport = self.viewport_bounds.get();
        let vw = f32::from(viewport.size.width).max(200.0);
        let top_right = self.camera.world_to_screen(
            WPoint::new(el.bounds.right(), el.bounds.y),
            point(px(0.0), px(0.0)),
        );
        let target_path = anchor.target_path().to_owned();
        let est_w = (target_path.chars().count() as f32 * 7.2 + 72.0).clamp(160.0, 360.0);
        let left = (f32::from(top_right.x) - est_w * 0.5).clamp(12.0, (vw - est_w - 12.0).max(12.0));
        let top = (f32::from(top_right.y) - 52.0).max(12.0);
        let jump_anchor = Some(anchor.clone());
        let jump_subpath = anchor.to_subpath();

        let target_origin = point(px(left), px(top));
        self.excerpt_preview_last_origin = Some(target_origin);
        let (eff_x, eff_y, swap_opacity) = if let Some(mut swap) = self.excerpt_preview_swap {
            swap.retarget(target_origin);
            let (pos, op, active) = swap.sample(Instant::now(), reduce_motion);
            if active {
                window.request_animation_frame();
                self.excerpt_preview_swap = Some(swap);
                (pos.x, pos.y, op)
            } else {
                self.excerpt_preview_swap = None;
                (target_origin.x, target_origin.y, 1.0)
            }
        } else {
            (target_origin.x, target_origin.y, 1.0)
        };
        let mut posed_sample = sample;
        posed_sample.opacity = (sample.opacity * swap_opacity).clamp(0.0, 1.0);
        let bounds_cell = self.excerpt_preview_bounds.clone();

        let pill = div()
            .id("canvas-doc-link-pill")
            .max_w(px(360.))
            .px(SPACING.inset)
            .py(SPACING.stack_tight)
            .rounded(RADIUS.control)
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.modal_shadow())
            .flex()
            .flex_col()
            .gap(px(2.))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |pane, _, _, cx| {
                pane.dismiss_excerpt_preview(cx);
                cx.emit(CanvasEvent::JumpToAnchor {
                    anchor: jump_anchor.clone(),
                    fallback_file: file.clone(),
                    fallback_subpath: jump_subpath.clone(),
                });
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .child(
                        crate::ui::icon(IconName::FileText)
                            .size(px(12.5))
                            .text_color(gpui_kit::rgb(palette.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui_kit::rgb(palette.text))
                            .child(target_path),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(gpui_kit::rgb(palette.muted))
                    .child(i18n_canvas::DOC_OPEN_HINT.get()),
            );

        // Full-width bottom bridge reaches down to the top-right trigger icon.
        div()
            .id("canvas-doc-link-bridge")
            .absolute()
            .left(eff_x)
            .top(eff_y)
            .pb(px(16.))
            .occlude()
            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                pane.set_excerpt_card_hovered(*hovered, cx);
            }))
            .child(crate::ui::popover_pose_motion(
                div()
                    .relative()
                    .child(pill)
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                bounds_cell.set(Some(bounds));
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    ),
                crate::ui::PopoverDirection::Up,
                4.0,
                posed_sample,
                reduce_motion,
            ))
            .into_any_element()
    }
}

fn canvas_excerpt_markdown_style(body_size: Pixels, cx: &App) -> TextViewStyle {
    let palette = active_palette();
    let base = TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx));
    let base = markdown_editor::markdown_table_style(base);
    let selection = Hsla::from(gpui_kit::rgb(palette.accent)).alpha(if palette.is_dark() {
        0.28
    } else {
        0.16
    });
    let code_bg = gpui_kit::rgb(palette.code_background);
    let body_f = f32::from(body_size);
    crate::ui::apply_inline_code_style(
        base.with_paragraph_gap(rems(0.65)).with_heading(move |level| {
            let scale = crate::ui::markdown_heading_scale(level);
            StyleRefinement::default()
                .text_size(px(body_f * scale))
                .font_weight(FontWeight::SEMIBOLD)
        }),
        StyleRefinement::default()
            .text_size(px((body_f * 0.92).max(8.0)))
            .bg(code_bg),
    )
    .with_code_block(
        StyleRefinement::default()
            .text_size(px((body_f * 0.9).max(8.0)))
            .rounded(RADIUS.control)
            .bg(code_bg),
    )
    .with_selection(selection)
}
