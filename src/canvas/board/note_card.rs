//! Folio-styled rendering of `NoteCard`, `LinkCard`, and attached `ElementLink` top-right badges.
//!
//! Navigation and hover previews are strictly scoped to the top-right trigger icon on all cards
//! and linked elements so dragging or clicking the header/body never causes accidental navigation.

use std::path::Path;

use folio_canvas::{Element, ElementLink, KnowledgeAnchor, WPoint};
use gpui::{Hsla, MouseButton, point};
use gpui_kit::{
    assets::IconName,
    component::input::Input,
    prelude::FluentBuilder,
    *,
};

use crate::i18n::canvas as i18n_canvas;
use crate::ui::{RADIUS, SPACING};

use super::{CanvasEvent, CanvasPane};

impl CanvasPane {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_single_note_card(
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
        let dimmed = self.is_pending_erase(el);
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
        let eff_opacity = (el.style.opacity * if dimmed { 0.22 } else { 1.0 }).clamp(0.0, 1.0);

        if crate::files::is_card_markdown_path(anchor.target_path()) {
            if let Some(session) = self
                .sticky_card_editor
                .as_ref()
                .filter(|s| s.element_id == id)
            {
                let edit_w = sw.max(280.0);
                let edit_min_h = sh.max(150.0);
                let color_pane = cx.weak_entity();
                let remove_topic_pane = cx.weak_entity();
                let save_pane = cx.weak_entity();
                let cancel_pane = cx.weak_entity();
                let editor_card = crate::cards::sticky::render_sticky_inline_editor(
                    SharedString::from(format!("folio-sticky-note-edit-{id}")),
                    &session.editor,
                    session.color,
                    session.timestamp,
                    &session.topics,
                    &session.topic_input,
                    palette,
                    self.card_use_handwritten,
                    &self.markdown_font,
                    crate::cards::sticky::StickySurfaceMode::CanvasNode,
                    move |next_color, _window, cx| {
                        let _ = color_pane.update(cx, |pane, cx| {
                            pane.set_sticky_card_edit_color(next_color, cx);
                        });
                    },
                    move |topic, _window, cx| {
                        let _ = remove_topic_pane.update(cx, |pane, cx| {
                            pane.remove_sticky_card_edit_topic(&topic, cx);
                        });
                    },
                    move |window, cx| {
                        let _ = save_pane.update(cx, |pane, cx| {
                            pane.commit_sticky_card_edit(true, window, cx);
                        });
                    },
                    move |window, cx| {
                        let _ = cancel_pane.update(cx, |pane, cx| {
                            pane.commit_sticky_card_edit(false, window, cx);
                        });
                    },
                    cx,
                );
                return div()
                    .absolute()
                    .left(local_tl.x)
                    .top(local_tl.y)
                    .w(px(edit_w))
                    .min_h(px(edit_min_h))
                    .occlude()
                    .child(editor_card)
                    .into_any_element();
            }
            let card_doc = self.resolve_card_doc(anchor.target_path(), cx);
            let card_color = card_doc
                .as_ref()
                .map_or(crate::cards::CardColor::Wheat, |c| c.color);
            let paper = card_color.paper(palette.is_dark());
            let muted_fg: Hsla = gpui_kit::rgb(paper.muted).into();
            let text_fg: Hsla = gpui_kit::rgb(paper.text).into();
            let hover_chip: Hsla = if palette.is_dark() {
                gpui_kit::rgba(0xffffff18).into()
            } else {
                gpui_kit::rgba(0x00000010).into()
            };
            let icon_btn_sz = (22.0 * zoom).clamp(16.0, 26.0);
            let open_button = div()
                .id(SharedString::from(format!("folio-sticky-open-icon-{id}")))
                .w(px(icon_btn_sz))
                .h(px(icon_btn_sz))
                .rounded(RADIUS.chip)
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(muted_fg)
                .hover(move |s| s.bg(hover_chip).text_color(text_fg))
                .on_hover(cx.listener(move |pane, hovered: &bool, window, cx| {
                    let instant = crate::ui::is_instant_hover_modifier(window.modifiers());
                    if !*hovered {
                        pane.set_excerpt_trigger_hovered(id, false, false, cx);
                    } else if pane.can_open_hover_preview() {
                        pane.set_excerpt_trigger_hovered(id, true, instant, cx);
                    }
                }))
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
                        .size(px((12.0 * zoom).clamp(9.0, 14.0))),
                )
                .into_any_element();

            let fallback_label = Path::new(anchor.target_path())
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(anchor.target_path());
            return crate::cards::sticky::render_canvas_sticky_card(
                SharedString::from(format!("folio-sticky-note-card-{id}")),
                card_doc.as_ref(),
                fallback_label,
                local_tl,
                sw,
                sh,
                zoom,
                selected,
                eff_opacity,
                palette,
                self.card_use_handwritten,
                &self.markdown_font,
                self.md_extensions.clone(),
                open_button,
                cx,
            );
        }

        let card_bg: Hsla = card_background(el, palette);
        let border_color: Hsla = if selected {
            gpui_kit::rgb(palette.accent).into()
        } else {
            palette.card_border().into()
        };

        let (kind_key, file_name, badge_detail) = note_card_badge_parts(anchor);
        let badge_label = i18n_canvas::anchor_kind_label(kind_key);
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

        let show_content = zoom >= 0.35;
        let pad_x = (12.0 * zoom).clamp(6.0, 16.0);
        let pad_y = (9.0 * zoom).clamp(4.0, 12.0);
        let header_font = (11.5 * zoom).clamp(9.0, 14.0);
        let note_font = (13.0 * zoom).clamp(10.0, 17.0);
        let body_font = (12.5 * zoom).clamp(9.5, 16.0);
        let radius = (10.0 * zoom).clamp(4.0, 14.0);
        let icon_btn_sz = (22.0 * zoom).clamp(16.0, 26.0);
        let hover_bg: Hsla = gpui_kit::rgb(palette.hover).into();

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
            .shadow(card_shadow(palette))
            .opacity(eff_opacity)
            .overflow_hidden()
            .flex()
            .flex_col()
            .when(show_content, |card| {
                card.px(px(pad_x))
                    .py(px(pad_y))
                    .gap(px((6.0 * zoom).clamp(3.0, 8.0)))
                    .child(
                        // Header row: left badge & title are non-navigating (select/drag safely);
                        // ONLY the top-right icon triggers hover preview & click navigation.
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline_tight)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px((5.0 * zoom).clamp(3.0, 6.0)))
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
                                    .w(px(icon_btn_sz))
                                    .h(px(icon_btn_sz))
                                    .rounded(RADIUS.chip)
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(gpui_kit::rgb(palette.muted))
                                    .hover(move |s| {
                                        s.bg(hover_bg).text_color(gpui_kit::rgb(palette.accent))
                                    })
                                    .on_hover(cx.listener(move |pane, hovered: &bool, window, cx| {
                                        let instant = crate::ui::is_instant_hover_modifier(
                                            window.modifiers(),
                                        );
                                        if !*hovered {
                                            pane.set_excerpt_trigger_hovered(id, false, false, cx);
                                        } else if pane.can_open_hover_preview() {
                                            pane.set_excerpt_trigger_hovered(
                                                id, true, instant, cx,
                                            );
                                        }
                                    }))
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
                                            .size(px((12.0 * zoom).clamp(9.0, 14.0))),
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

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_single_link_card(
        &self,
        el: &Element,
        url: &str,
        title: Option<&str>,
        note: Option<&str>,
        zoom: f32,
        palette: crate::theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = el.id;
        let selected = self.selection.contains(&id);
        let dimmed = self.is_pending_erase(el);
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

        let card_bg = card_background(el, palette);
        let border_color: Hsla = if selected {
            gpui_kit::rgb(palette.accent).into()
        } else {
            palette.card_border().into()
        };

        let host = extract_url_host(url);
        let header_title = title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(host)
            .to_owned();
        let user_note = note
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let url_owned = url.to_owned();
        let url_display = url.to_owned();

        let show_content = zoom >= 0.35;
        let pad_x = (12.0 * zoom).clamp(6.0, 16.0);
        let pad_y = (9.0 * zoom).clamp(4.0, 12.0);
        let header_font = (11.5 * zoom).clamp(9.0, 14.0);
        let note_font = (13.0 * zoom).clamp(10.0, 17.0);
        let url_font = (11.5 * zoom).clamp(8.5, 13.5);
        let radius = (10.0 * zoom).clamp(4.0, 14.0);
        let icon_btn_sz = (22.0 * zoom).clamp(16.0, 26.0);
        let hover_bg: Hsla = gpui_kit::rgb(palette.hover).into();
        let eff_opacity = (el.style.opacity * if dimmed { 0.22 } else { 1.0 }).clamp(0.0, 1.0);

        div()
            .id(SharedString::from(format!("folio-link-card-{id}")))
            .absolute()
            .left(local_tl.x)
            .top(local_tl.y)
            .w(px(sw))
            .h(px(sh))
            .rounded(px(radius))
            .bg(card_bg)
            .border_1()
            .border_color(border_color)
            .shadow(card_shadow(palette))
            .opacity(eff_opacity)
            .overflow_hidden()
            .flex()
            .flex_col()
            .when(show_content, |card| {
                card.px(px(pad_x))
                    .py(px(pad_y))
                    .gap(px((5.0 * zoom).clamp(3.0, 7.0)))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline_tight)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px((5.0 * zoom).clamp(3.0, 6.0)))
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
                                            .child(i18n_canvas::anchor_kind_label("link")),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(header_font))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(gpui_kit::rgb(palette.text))
                                            .child(header_title),
                                    ),
                            )
                            .child(
                                // ONLY top-right icon triggers hover preview & external open.
                                div()
                                    .id(SharedString::from(format!("folio-link-open-icon-{id}")))
                                    .w(px(icon_btn_sz))
                                    .h(px(icon_btn_sz))
                                    .rounded(RADIUS.chip)
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(gpui_kit::rgb(palette.muted))
                                    .hover(move |s| {
                                        s.bg(hover_bg).text_color(gpui_kit::rgb(palette.accent))
                                    })
                                    .on_hover(cx.listener(move |pane, hovered: &bool, window, cx| {
                                        let instant = crate::ui::is_instant_hover_modifier(
                                            window.modifiers(),
                                        );
                                        if !*hovered {
                                            pane.set_excerpt_trigger_hovered(id, false, false, cx);
                                        } else if pane.can_open_hover_preview() {
                                            pane.set_excerpt_trigger_hovered(
                                                id, true, instant, cx,
                                            );
                                        }
                                    }))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |pane, _, _, cx| {
                                        pane.dismiss_excerpt_preview(cx);
                                        cx.emit(CanvasEvent::OpenExternalUrl(url_owned.clone()));
                                    }))
                                    .child(
                                        crate::ui::icon(IconName::ExternalLink)
                                            .size(px((12.0 * zoom).clamp(9.0, 14.0))),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(px(url_font))
                            .text_color(gpui_kit::rgb(palette.muted))
                            .child(url_display),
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
                                        .flex_1()
                                        .min_h_0()
                                        .overflow_hidden()
                                        .text_size(px(note_font))
                                        .line_height(relative(1.45))
                                        .text_color(gpui_kit::rgb(palette.text))
                                        .child(note_text),
                                )
                            })
                        },
                    )
            })
            .into_any_element()
    }

    /// Floating top-right link icon attached to any shape, text, image, or card (matching Image 6).
    pub(super) fn render_element_link_badge(
        &self,
        el: &Element,
        link: &ElementLink,
        palette: crate::theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = el.id;
        let dimmed = self.is_pending_erase(el);
        let top_right = self.camera.world_to_screen(
            WPoint::new(el.bounds.right(), el.bounds.y),
            point(px(0.0), px(0.0)),
        );
        let accent: Hsla = gpui_kit::rgb(palette.accent).into();
        let hover_bg: Hsla = gpui_kit::rgb(palette.selection).into();
        let link_clone = link.clone();
        let icon_name = match link {
            ElementLink::External { .. } => IconName::ExternalLink,
            ElementLink::Document { .. } => IconName::FileText,
        };

        div()
            .id(SharedString::from(format!("folio-el-link-badge-{id}")))
            .absolute()
            .left(top_right.x + px(4.0))
            .top(top_right.y - px(6.0))
            .w(px(22.0))
            .h(px(22.0))
            .rounded(RADIUS.chip)
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(palette.card_border())
            .shadow_xs()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .opacity(if dimmed { 0.22 } else { 1.0 })
            .text_color(accent)
            .hover(move |s| s.bg(hover_bg))
            .on_hover(cx.listener(move |pane, hovered: &bool, window, cx| {
                let instant = crate::ui::is_instant_hover_modifier(window.modifiers());
                if !*hovered {
                    pane.set_excerpt_trigger_hovered(id, false, false, cx);
                } else if pane.can_open_hover_preview() {
                    pane.set_excerpt_trigger_hovered(id, true, instant, cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |pane, _, _, cx| {
                pane.dismiss_excerpt_preview(cx);
                match &link_clone {
                    ElementLink::External { url, .. } => {
                        cx.emit(CanvasEvent::OpenExternalUrl(url.clone()));
                    }
                    ElementLink::Document { anchor } => {
                        cx.emit(CanvasEvent::JumpToAnchor {
                            anchor: Some(anchor.clone()),
                            fallback_file: Some(anchor.target_path().to_owned()),
                            fallback_subpath: anchor.to_subpath(),
                        });
                    }
                }
            }))
            .child(crate::ui::icon(icon_name).size(px(12.5)))
            .into_any_element()
    }
}

fn card_background(el: &Element, palette: crate::theme::Palette) -> Hsla {
    if let Some(bg_u32) = el.style.background {
        let base: Hsla = palette.elevated_surface().into();
        let tint = folio_canvas::render::rough::color_u32(bg_u32, 1.0);
        let mix = if palette.is_dark() { 0.18 } else { 0.34 };
        base.blend(tint.alpha(mix))
    } else {
        palette.elevated_surface().into()
    }
}

fn card_shadow(palette: crate::theme::Palette) -> Vec<gpui::BoxShadow> {
    if palette.is_dark() {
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
    }
}

pub(super) fn extract_url_host(url: &str) -> &str {
    let without_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    without_scheme
        .split(['/', '?', '#'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(url)
}

fn note_card_badge_parts(anchor: &KnowledgeAnchor) -> (&'static str, String, Option<String>) {
    let file_name = Path::new(anchor.target_path())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(anchor.target_path())
        .to_owned();
    match anchor {
        KnowledgeAnchor::MarkdownFile { .. } => ("doc", file_name, None),
        KnowledgeAnchor::MarkdownHeading { heading, .. } => (
            "section",
            file_name,
            (!heading.trim().is_empty()).then(|| heading.clone()),
        ),
        KnowledgeAnchor::MarkdownQuote { heading_path, .. } => {
            ("quote", file_name, heading_path.last().cloned())
        }
        KnowledgeAnchor::PdfPage { page, .. } => ("pdf-page", file_name, Some(format!("P.{page}"))),
        KnowledgeAnchor::PdfAnnotation { page, .. } => {
            ("pdf-annot", file_name, Some(format!("P.{page}")))
        }
        KnowledgeAnchor::KbChunk { page, heading, .. } => {
            let detail = page.map(|p| format!("P.{p}")).or_else(|| heading.clone());
            ("kb", file_name, detail)
        }
    }
}
