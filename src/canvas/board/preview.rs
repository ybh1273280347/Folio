//! Hover preview popover for NoteCard elements with full Markdown + LaTeX rendering.

use std::path::Path;
use std::time::Duration;

use folio_canvas::{ElementId, ElementKind, KnowledgeAnchor, WPoint};
use gpui::{Hsla, MouseButton, ScrollEvent, linear_color_stop, linear_gradient, point};
use gpui_kit::{
    assets::IconName,
    base::{TextView, TextViewStyle},
    prelude::FluentBuilder,
    *,
};

use crate::theme::palette as active_palette;
use crate::ui::{RADIUS, SPACING};

use super::{CanvasEvent, CanvasPane};

pub(super) struct ExcerptPreviewState {
    pub(super) element_id: ElementId,
    pub(super) open: bool,
    pub(super) presence: crate::ui::MotionPresence,
    pub(super) trigger_hovered: bool,
    pub(super) card_hovered: bool,
    pub(super) copied: bool,
    pub(super) scroll: ScrollHandle,
    pub(super) dismiss_task: Option<Task<()>>,
}

impl CanvasPane {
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
        if let Some(state) = &mut self.excerpt_preview
            && state.element_id == element_id
        {
            state.open = true;
            state.trigger_hovered = true;
            state.dismiss_task = None;
            cx.notify();
            return;
        }
        self.excerpt_preview = Some(ExcerptPreviewState {
            element_id,
            open: true,
            presence: crate::ui::MotionPresence::default(),
            trigger_hovered: true,
            card_hovered: false,
            copied: false,
            scroll: ScrollHandle::new(),
            dismiss_task: None,
        });
        cx.notify();
    }

    pub(super) fn set_excerpt_trigger_hovered(
        &mut self,
        element_id: ElementId,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        if hovered {
            self.open_excerpt_preview(element_id, cx);
            return;
        }
        if let Some(state) = &mut self.excerpt_preview
            && state.element_id == element_id
        {
            state.trigger_hovered = false;
            if !state.card_hovered {
                self.schedule_excerpt_preview_dismiss(cx);
            }
        }
    }

    pub(super) fn set_excerpt_card_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.excerpt_preview {
            state.card_hovered = hovered;
            if hovered {
                state.open = true;
                state.dismiss_task = None;
            } else if !state.trigger_hovered {
                self.schedule_excerpt_preview_dismiss(cx);
            }
            cx.notify();
        }
    }

    fn schedule_excerpt_preview_dismiss(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.excerpt_preview else {
            return;
        };
        let element_id = state.element_id;
        state.dismiss_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let _ = this.update(cx, |pane, cx| {
                if let Some(state) = &mut pane.excerpt_preview
                    && state.element_id == element_id
                    && state.open
                    && !state.trigger_hovered
                    && !state.card_hovered
                {
                    state.open = false;
                    state.dismiss_task = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn dismiss_excerpt_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.excerpt_preview
            && state.open
        {
            state.open = false;
            cx.notify();
        }
    }

    pub(super) fn render_excerpt_preview_popover(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.excerpt_preview.as_ref()?.open;
        if !self.excerpt_preview.as_ref()?.presence.should_render(open) {
            self.excerpt_preview = None;
            return None;
        }
        if cx.reduce_motion()
            && let Some(state) = &mut self.excerpt_preview
        {
            state.presence.snap(open);
        }
        let sample = crate::ui::sample_presence(
            &mut self.excerpt_preview.as_mut()?.presence,
            open,
            crate::ui::motion::HOVER_CARD,
            window,
        );
        if !open && !sample.active && sample.raw <= 0.0 {
            self.excerpt_preview = None;
            return None;
        }
        let (element_id, copied, scroll) = {
            let state = self.excerpt_preview.as_ref()?;
            (state.element_id, state.copied, state.scroll.clone())
        };
        let el = self.scene.get(element_id)?;
        let ElementKind::NoteCard { anchor, note, file } = &el.kind else {
            return None;
        };
        let excerpt = anchor.excerpt_text()?;
        let user_note = note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let normalized = self.normalized_excerpt_markdown(excerpt);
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
            match anchor {
                KnowledgeAnchor::PdfAnnotation { page, .. }
                | KnowledgeAnchor::PdfPage { page, .. } => format!("{name} · P.{page}"),
                _ => name,
            }
        };
        let jump_anchor = Some(anchor.clone());
        let jump_file = file.clone();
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
        let excerpt_for_copy = excerpt.to_owned();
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
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_hover(cx.listener(|pane, hovered: &bool, _, cx| {
                pane.set_excerpt_card_hovered(*hovered, cx);
            }))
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

        Some(
            div()
                .absolute()
                .left(px(pop_left))
                .top(px(pop_top))
                .child(crate::ui::popover_pose(
                    popover_card,
                    preview_direction,
                    4.0,
                    sample,
                ))
                .into_any_element(),
        )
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
