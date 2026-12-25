//! Lightweight Folio modal for creating external `LinkCard`s and attaching external or
//! project-document links (`ElementLink`) onto any canvas element.

use folio_canvas::{Element, ElementId, ElementLink, ElementStyle, WPoint};
use gpui::{MouseButton, Subscription};
use gpui_kit::{
    assets::IconName,
    component::input::{Input, InputEvent, InputState},
    prelude::FluentBuilder,
    *,
};

use crate::i18n::canvas as i18n_canvas;
use crate::theme::palette as active_palette;
use crate::ui::{RADIUS, SPACING};

use super::{CanvasEvent, CanvasPane};

#[derive(Clone, Copy, Debug)]
pub(super) enum LinkDialogMode {
    CreateCard { world_pos: WPoint },
    AttachElement { element_id: ElementId },
}

pub(super) struct LinkDialogState {
    pub(super) mode: LinkDialogMode,
    pub(super) url_input: Entity<InputState>,
    pub(super) title_input: Option<Entity<InputState>>,
    pub(super) error: Option<String>,
    _subs: Vec<Subscription>,
}

/// Returns true if `raw` is a single-line `http://` or `https://` URL without whitespace.
pub(super) fn is_http_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.contains(char::is_whitespace) || trimmed.contains('\n') || trimmed.contains('\r') {
        return false;
    }
    (trimmed.starts_with("https://") && trimmed.len() > "https://".len())
        || (trimmed.starts_with("http://") && trimmed.len() > "http://".len())
}

/// Normalizes user-typed URL input: accepts `http(s)://...`, or upgrades bare `domain.tld/...` to `https://...`.
pub(super) fn normalize_external_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) {
        return None;
    }
    if is_http_url(trimmed) {
        return Some(trimmed.to_owned());
    }
    if trimmed.contains('.') && !trimmed.contains("://") {
        let candidate = format!("https://{trimmed}");
        if is_http_url(&candidate) {
            return Some(candidate);
        }
    }
    None
}

impl CanvasPane {
    pub(super) fn open_create_link_card_dialog(
        &mut self,
        world_pos: WPoint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        self.close_more_menu(cx);
        self.dismiss_excerpt_preview(cx);
        let url_input = cx.new(|cx| {
            let st = InputState::new(window, cx)
                .placeholder(i18n_canvas::LINK_URL_PLACEHOLDER.get());
            st.focus(window, cx);
            st
        });
        let title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_canvas::LINK_TITLE_PLACEHOLDER.get())
        });
        let sub_url = cx.subscribe_in(&url_input, window, |pane, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                pane.submit_link_dialog(window, cx);
            }
        });
        let sub_title =
            cx.subscribe_in(&title_input, window, |pane, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    pane.submit_link_dialog(window, cx);
                }
            });
        self.link_dialog = Some(LinkDialogState {
            mode: LinkDialogMode::CreateCard { world_pos },
            url_input,
            title_input: Some(title_input),
            error: None,
            _subs: vec![sub_url, sub_title],
        });
        cx.notify();
    }

    pub(super) fn open_attach_link_dialog(
        &mut self,
        element_id: ElementId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        self.close_more_menu(cx);
        self.dismiss_excerpt_preview(cx);
        let existing_url = self
            .scene
            .get(element_id)
            .and_then(|e| e.link.as_ref())
            .and_then(|l| l.external_url())
            .unwrap_or("")
            .to_owned();
        let url_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder(i18n_canvas::LINK_URL_PLACEHOLDER.get());
            if !existing_url.is_empty() {
                st.set_value(existing_url, window, cx);
            }
            st.focus(window, cx);
            st
        });
        let sub_url = cx.subscribe_in(&url_input, window, |pane, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                pane.submit_link_dialog(window, cx);
            }
        });
        self.link_dialog = Some(LinkDialogState {
            mode: LinkDialogMode::AttachElement { element_id },
            url_input,
            title_input: None,
            error: None,
            _subs: vec![sub_url],
        });
        cx.notify();
    }

    pub(super) fn close_link_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.link_dialog.take().is_some() {
            self.focus_handle.focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn submit_link_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dlg) = self.link_dialog.as_ref() else {
            return;
        };
        let mode = dlg.mode;
        let raw_url = dlg.url_input.read(cx).value().to_string();
        let raw_title = dlg
            .title_input
            .as_ref()
            .map(|i| i.read(cx).value().to_string());

        let Some(url) = normalize_external_url(&raw_url) else {
            if let Some(dlg) = self.link_dialog.as_mut() {
                dlg.error = Some(i18n_canvas::LINK_INVALID_URL.get().to_owned());
            }
            cx.notify();
            return;
        };

        self.link_dialog = None;
        match mode {
            LinkDialogMode::CreateCard { world_pos } => {
                self.add_link_card(url, raw_title, None, Some(world_pos), cx);
            }
            LinkDialogMode::AttachElement { element_id } => {
                self.set_element_link(element_id, Some(ElementLink::external(url, None)), cx);
            }
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub fn add_link_card(
        &mut self,
        url: String,
        title: Option<String>,
        note: Option<String>,
        world_pos: Option<WPoint>,
        cx: &mut Context<Self>,
    ) {
        self.history.record(&self.scene);
        let center = world_pos.unwrap_or_else(|| self.viewport_center_world());
        let mut style = ElementStyle::default();
        style.background = None;
        let mut el = Element::new_link_card(center, url, title, note, style);
        el.bounds.x -= el.bounds.w * 0.5;
        el.bounds.y -= el.bounds.h * 0.5;
        let id = self.scene.add(el);
        self.selection = vec![id];
        self.emit_change(cx);
        cx.notify();
    }

    pub fn set_element_link(
        &mut self,
        element_id: ElementId,
        link: Option<ElementLink>,
        cx: &mut Context<Self>,
    ) {
        let changed = self
            .scene
            .get(element_id)
            .is_some_and(|el| el.link != link);
        if !changed {
            return;
        }
        self.history.record(&self.scene);
        if let Some(el) = self.scene.get_mut(element_id) {
            el.link = link;
        }
        self.emit_change(cx);
        cx.notify();
    }

    pub(super) fn render_link_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dlg = self.link_dialog.as_ref()?;
        let palette = active_palette();
        let accent = gpui_kit::rgb(palette.accent);
        let text_col = gpui_kit::rgb(palette.text);
        let muted_col = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let border_col = palette.card_border();

        let (title, attach_target, existing_link) = match dlg.mode {
            LinkDialogMode::CreateCard { .. } => {
                (i18n_canvas::LINK_DIALOG_CREATE_TITLE.get(), None, None)
            }
            LinkDialogMode::AttachElement { element_id } => (
                i18n_canvas::LINK_DIALOG_ATTACH_TITLE.get(),
                Some(element_id),
                self.scene.get(element_id).and_then(|e| e.link.clone()),
            ),
        };

        let existing_doc_label = existing_link
            .as_ref()
            .and_then(|l| l.document_anchor())
            .map(|a| a.target_path().to_owned());

        let modal = div()
            .id("canvas-link-dialog")
            .w(px(380.))
            .p(SPACING.inset_surface)
            .rounded(RADIUS.card)
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(border_col)
            .shadow(palette.modal_shadow())
            .flex()
            .flex_col()
            .gap(SPACING.stack)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_col)
                            .child(
                                crate::ui::icon(IconName::ExternalLink)
                                    .size(px(14.))
                                    .text_color(accent),
                            )
                            .child(title),
                    )
                    .child(
                        div()
                            .id("canvas-link-dialog-close")
                            .w(px(24.))
                            .h(px(24.))
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(muted_col)
                            .hover(move |s| s.bg(hover_bg).text_color(text_col))
                            .on_click(cx.listener(|pane, _, window, cx| {
                                pane.close_link_dialog(window, cx);
                            }))
                            .child(crate::ui::icon(IconName::Close).size(px(13.))),
                    ),
            )
            .child(
                div()
                    .px(SPACING.inline)
                    .py(px(5.))
                    .rounded(RADIUS.control)
                    .border_1()
                    .border_color(border_col)
                    .bg(palette.island_canvas())
                    .child(
                        Input::new(&dlg.url_input)
                            .appearance(false)
                            .cleanable(true)
                            .text_size(px(13.)),
                    ),
            )
            .when_some(dlg.title_input.clone(), |m, title_in| {
                m.child(
                    div()
                        .px(SPACING.inline)
                        .py(px(5.))
                        .rounded(RADIUS.control)
                        .border_1()
                        .border_color(border_col)
                        .bg(palette.island_canvas())
                        .child(
                            Input::new(&title_in)
                                .appearance(false)
                                .cleanable(true)
                                .text_size(px(13.)),
                        ),
                )
            })
            .when_some(existing_doc_label, |m, doc_path| {
                m.child(
                    div()
                        .px(SPACING.inline)
                        .py(px(5.))
                        .rounded(RADIUS.control)
                        .bg(gpui_kit::rgb(palette.selection))
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .text_size(px(12.))
                        .text_color(accent)
                        .child(crate::ui::icon(IconName::FileText).size(px(12.5)))
                        .child(div().flex_1().min_w_0().truncate().child(doc_path)),
                )
            })
            .when_some(dlg.error.clone(), |m, err| {
                m.child(
                    div()
                        .text_size(px(12.))
                        .text_color(gpui_kit::rgb(0xe03131))
                        .child(err),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .when_some(attach_target, |row, eid| {
                                row.child(
                                    div()
                                        .id("canvas-link-pick-doc")
                                        .px(SPACING.inline)
                                        .h(px(28.))
                                        .rounded(RADIUS.control)
                                        .border_1()
                                        .border_color(border_col)
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline_tight)
                                        .cursor_pointer()
                                        .text_size(px(12.))
                                        .text_color(text_col)
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(move |pane, _, window, cx| {
                                            pane.close_link_dialog(window, cx);
                                            cx.emit(CanvasEvent::RequestDocumentLinkPicker {
                                                element_id: eid,
                                            });
                                        }))
                                        .child(
                                            crate::ui::icon(IconName::FileText)
                                                .size(px(12.5))
                                                .text_color(accent),
                                        )
                                        .child(i18n_canvas::LINK_PICK_DOC.get()),
                                )
                                .when(existing_link.is_some(), |r| {
                                    r.child(
                                        div()
                                            .id("canvas-link-remove")
                                            .px(SPACING.inline)
                                            .h(px(28.))
                                            .rounded(RADIUS.control)
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .text_size(px(12.))
                                            .text_color(gpui_kit::rgb(0xe03131))
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(move |pane, _, window, cx| {
                                                pane.set_element_link(eid, None, cx);
                                                pane.close_link_dialog(window, cx);
                                            }))
                                            .child(i18n_canvas::LINK_REMOVE.get()),
                                    )
                                })
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .child(
                                div()
                                    .id("canvas-link-cancel")
                                    .px(SPACING.inset)
                                    .h(px(28.))
                                    .rounded(RADIUS.control)
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_size(px(12.))
                                    .text_color(muted_col)
                                    .hover(move |s| s.bg(hover_bg).text_color(text_col))
                                    .on_click(cx.listener(|pane, _, window, cx| {
                                        pane.close_link_dialog(window, cx);
                                    }))
                                    .child(i18n_canvas::LINK_CANCEL.get()),
                            )
                            .child(
                                div()
                                    .id("canvas-link-confirm")
                                    .px(SPACING.inset)
                                    .h(px(28.))
                                    .rounded(RADIUS.control)
                                    .bg(accent)
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(crate::theme::on_accent())
                                    .on_click(cx.listener(|pane, _, window, cx| {
                                        pane.submit_link_dialog(window, cx);
                                    }))
                                    .child(i18n_canvas::LINK_CONFIRM.get()),
                            ),
                    ),
            );

        Some(
            div()
                .id("canvas-link-dialog-backdrop")
                .absolute()
                .inset_0()
                .bg(gpui::rgba(0x00000028))
                .flex()
                .items_center()
                .justify_center()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|pane, _, window, cx| {
                        pane.close_link_dialog(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_mouse_move(|_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(modal)
                .into_any_element(),
        )
    }
}
