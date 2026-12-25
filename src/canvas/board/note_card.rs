//! Folio-styled rendering of `ElementKind::NoteCard` elements with source badges,
//! hover preview triggers, jump-to-source links, and inline note editing.

use std::path::Path;

use folio_canvas::{Element, ElementKind, KnowledgeAnchor, WBounds, WPoint};
use gpui::{Hsla, MouseButton, point};
use gpui_kit::{
    assets::IconName,
    component::input::Input,
    prelude::FluentBuilder,
    *,
};

use crate::i18n::canvas as i18n_canvas;
use crate::theme::palette as active_palette;
use crate::ui::{RADIUS, SPACING};

use super::{CanvasEvent, CanvasPane};

impl CanvasPane {
    pub(super) fn render_note_cards(
        &self,
        viewport: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let palette = active_palette();
        let zoom = self.camera.zoom as f32;
        let vw = f64::from(viewport.size.width);
        let vh = f64::from(viewport.size.height);
        let view_world = WBounds::new(
            self.camera.x - 160.0 / self.camera.zoom,
            self.camera.y - 160.0 / self.camera.zoom,
            (vw + 320.0) / self.camera.zoom,
            (vh + 320.0) / self.camera.zoom,
        );

        let mut cards = Vec::new();
        for el in &self.scene.elements {
            let ElementKind::NoteCard { anchor, note, file } = &el.kind else {
                continue;
            };
            if !el.bounds.intersects(&view_world) {
                continue;
            }
            cards.push(self.render_single_note_card(el, anchor, note.as_deref(), file.as_deref(), zoom, palette, cx));
        }
        cards
    }

    #[allow(clippy::too_many_arguments)]
    fn render_single_note_card(
        &self,
        el: &Element,
        anchor: &KnowledgeAnchor,
        note: Option<&str>,
        file: Option<&str>,
        zoom: f32,
        palette: crate::theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = el.id;
        let selected = self.selection.contains(&id);
        let editing_note = self
            .note_card_editor
            .as_ref()
            .filter(|(eid, _)| *eid == id)
            .map(|(_, input)| input.clone());

        let local_tl = self
            .camera
            .world_to_screen(WPoint::new(el.bounds.x, el.bounds.y), point(px(0.0), px(0.0)));
        let sw = f32::from(self.camera.scale(el.bounds.w)).max(24.0);
        let sh = f32::from(self.camera.scale(el.bounds.h)).max(24.0);

        let card_bg: Hsla = if let Some(bg_u32) = el.style.background {
            let base: Hsla = palette.elevated_surface().into();
            let tint = folio_canvas::render::rough::color_u32(bg_u32, 1.0);
            let mix = if palette.is_dark() { 0.18 } else { 0.34 };
            base.blend(tint.alpha(mix))
        } else {
            palette.elevated_surface().into()
        };

        let border_color: Hsla = if selected {
            gpui_kit::rgb(palette.accent).into()
        } else {
            palette.card_border().into()
        };

        let (kind_key, file_name, badge_detail) = note_card_badge_parts(anchor);
        let badge_label = i18n_canvas::anchor_kind_label(kind_key);
        let has_excerpt = anchor.excerpt_text().is_some();
        let excerpt_preview_text = anchor.excerpt_text().map(|e| {
            e.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .take(8)
                .collect::<Vec<_>>()
                .join("\n")
        });
        let user_note = note
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let jump_anchor = Some(anchor.clone());
        let jump_file = file.map(str::to_owned);
        let jump_subpath = anchor.to_subpath();

        let show_content = zoom >= 0.35;
        let pad_x = (12.0 * zoom).clamp(6.0, 16.0);
        let pad_y = (9.0 * zoom).clamp(4.0, 12.0);
        let header_font = (11.5 * zoom).clamp(9.0, 14.0);
        let note_font = (13.0 * zoom).clamp(10.0, 17.0);
        let body_font = (12.5 * zoom).clamp(9.5, 16.0);
        let radius = (10.0 * zoom).clamp(4.0, 14.0);

        let shadow = if palette.is_dark() {
            vec![gpui::BoxShadow {
                color: gpui::rgba(0x00000044).into(),
                offset: point(px(0.), px(4.)),
                blur_radius: px(14.),
                spread_radius: px(-2.),
                inset: false,
            }]
        } else {
            vec![gpui::BoxShadow {
                color: gpui::rgba(0x00000014).into(),
                offset: point(px(0.), px(3.)),
                blur_radius: px(12.),
                spread_radius: px(-2.),
                inset: false,
            }]
        };

        div()
            .id(SharedString::from(format!("folio-note-card-{id}")))
            .absolute()
            .left(local_tl.x)
            .top(local_tl.y)
            .w(px(sw))
            .h(px(sh))
            .rounded(px(radius))
            .bg(card_bg)
            .border_1()
            .border_color(border_color)
            .shadow(shadow)
            .overflow_hidden()
            .flex()
            .flex_col()
            .when(has_excerpt && self.drag.is_idle(), |card| {
                card.on_hover(cx.listener(move |pane, hovered: &bool, _, cx| {
                    if pane.drag.is_idle() && pane.tool == folio_canvas::ActiveTool::Select {
                        pane.set_excerpt_trigger_hovered(id, *hovered, cx);
                    }
                }))
            })
            .when(show_content, |card| {
                card.px(px(pad_x))
                    .py(px(pad_y))
                    .gap(px((6.0 * zoom).clamp(3.0, 8.0)))
                    .child(
                        // Header row: kind badge + clickable source file jump button
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline_tight)
                            .child(
                                div()
                                    .id(SharedString::from(format!("folio-note-jump-{id}")))
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px((5.0 * zoom).clamp(3.0, 6.0)))
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |pane, _, _, cx| {
                                        pane.dismiss_excerpt_preview(cx);
                                        cx.emit(CanvasEvent::JumpToAnchor {
                                            anchor: jump_anchor.clone(),
                                            fallback_file: jump_file.clone(),
                                            fallback_subpath: jump_subpath.clone(),
                                        });
                                    }))
                                    .child(
                                        div()
                                            .px(px((5.0 * zoom).clamp(3.0, 6.0)))
                                            .py(px((1.5 * zoom).clamp(1.0, 2.5)))
                                            .rounded(RADIUS.chip)
                                            .bg(gpui_kit::rgb(palette.selection))
                                            .text_size(px((header_font - 1.0).max(8.5)))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(gpui_kit::rgb(palette.accent))
                                            .flex_shrink_0()
                                            .child(badge_label),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(header_font))
                                            .text_color(gpui_kit::rgb(palette.muted))
                                            .hover(move |s| {
                                                s.text_color(gpui_kit::rgb(palette.accent))
                                            })
                                            .child(if let Some(detail) = badge_detail {
                                                format!("{file_name} · {detail}")
                                            } else {
                                                file_name
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("folio-note-open-icon-{id}")))
                                    .flex_shrink_0()
                                    .cursor_pointer()
                                    .text_color(gpui_kit::rgb(palette.muted))
                                    .hover(move |s| s.text_color(gpui_kit::rgb(palette.accent)))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click({
                                        let a = Some(anchor.clone());
                                        let f = file.map(str::to_owned);
                                        let sp = anchor.to_subpath();
                                        cx.listener(move |pane, _, _, cx| {
                                            pane.dismiss_excerpt_preview(cx);
                                            cx.emit(CanvasEvent::JumpToAnchor {
                                                anchor: a.clone(),
                                                fallback_file: f.clone(),
                                                fallback_subpath: sp.clone(),
                                            });
                                        })
                                    })
                                    .child(
                                        crate::ui::icon(IconName::ExternalLink)
                                            .size(px((11.5 * zoom).clamp(9.0, 14.0))),
                                    ),
                            ),
                    )
                    .when_some(editing_note, |card, input_state| {
                        card.child(
                            div()
                                .w_full()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    Input::new(&input_state)
                                        .appearance(false)
                                        .cleanable(false)
                                        .text_size(px(note_font)),
                                ),
                        )
                    })
                    .when(
                        self.note_card_editor
                            .as_ref()
                            .is_none_or(|(eid, _)| *eid != id),
                        |card| {
                            card.when_some(user_note, |card, note_text| {
                                card.child(
                                    div()
                                        .w_full()
                                        .text_size(px(note_font))
                                        .font_weight(FontWeight::MEDIUM)
                                        .line_height(relative(1.4))
                                        .text_color(gpui_kit::rgb(palette.text))
                                        .child(note_text),
                                )
                            })
                        },
                    )
                    .when_some(excerpt_preview_text, |card, body| {
                        card.child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .overflow_hidden()
                                .text_size(px(body_font))
                                .line_height(relative(1.5))
                                .text_color(gpui_kit::rgb(palette.muted))
                                .child(body),
                        )
                    })
            })
            .into_any_element()
    }
}

fn note_card_badge_parts(anchor: &KnowledgeAnchor) -> (&'static str, String, Option<String>) {
    let file_name = Path::new(anchor.target_path())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(anchor.target_path())
        .to_owned();
    match anchor {
        KnowledgeAnchor::MarkdownFile { .. } => ("doc", file_name, None),
        KnowledgeAnchor::MarkdownHeading { heading, .. } => {
            ("section", file_name, (!heading.trim().is_empty()).then(|| heading.clone()))
        }
        KnowledgeAnchor::MarkdownQuote { heading_path, .. } => {
            ("quote", file_name, heading_path.last().cloned())
        }
        KnowledgeAnchor::PdfPage { page, .. } => ("pdf-page", file_name, Some(format!("P.{page}"))),
        KnowledgeAnchor::PdfAnnotation { page, .. } => {
            ("pdf-annot", file_name, Some(format!("P.{page}")))
        }
        KnowledgeAnchor::KbChunk { page, heading, .. } => {
            let detail = page
                .map(|p| format!("P.{p}"))
                .or_else(|| heading.clone());
            ("kb", file_name, detail)
        }
    }
}
