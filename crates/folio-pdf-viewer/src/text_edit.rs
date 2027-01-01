use super::*;
use folio_pdf::edit::{EditDocument, Paragraph};
use folio_ui::FolioTooltipExt as _;
use gpui_kit::component::input::{Textarea, TextareaState};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct EditMode {
    document: Option<Arc<EditDocument>>,
    pages: HashMap<usize, Vec<Arc<Paragraph>>>,
    loading: Option<gpui::Task<()>>,
    draft: Option<Draft>,
}

struct Draft {
    page: usize,
    block: Arc<Paragraph>,
    input: Entity<TextareaState>,
    saving: bool,
}

impl PdfView {
    pub fn is_editing_text(&self) -> bool {
        self.text_edit.is_some()
    }

    pub fn toggle_text_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mode) = &self.text_edit {
            if let Some(draft) = &mode.draft {
                if draft.saving {
                    return;
                }
                if draft.input.read(cx).value().as_ref() != draft.block.text.as_str() {
                    draft.input.update(cx, |input, cx| input.focus(window, cx));
                    return;
                }
            }
            self.text_edit = None;
        } else {
            self.text_sel = None;
            self.sel_drag = None;
            self.palette_open = false;
            self.text_edit = Some(EditMode::default());
        }
        cx.emit(PdfEvent::EditModeChanged);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn cancel_text_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mode) = &mut self.text_edit else {
            return;
        };
        if mode.draft.as_ref().is_some_and(|d| d.saving) {
            return;
        }
        if mode.draft.take().is_none() {
            self.text_edit = None;
            cx.emit(PdfEvent::EditModeChanged);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    // Only one parse at a time. Dropping the mode on exit or document replacement
    // cancels publication of the previous revision's page indexes.
    pub(super) fn load_edit_blocks(
        &mut self,
        visible: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(mode) = &mut self.text_edit else {
            return;
        };
        mode.pages.retain(|page, _| visible.contains(page));
        if mode.loading.is_some() {
            return;
        }
        let Some(page) = visible
            .take_while(|&i| i < self.dims.len())
            .find(|i| !mode.pages.contains_key(i))
        else {
            return;
        };
        let Some(pdf) = self.pdf.clone() else { return };
        let document = mode.document.clone();
        let task = cx.background_executor().spawn(async move {
            let doc = match document {
                Some(doc) => doc,
                None => Arc::new(EditDocument::open(&pdf)?),
            };
            let blocks = doc.blocks(page)?;
            Ok::<_, String>((doc, blocks))
        });
        mode.loading = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(mode) = &mut this.text_edit else {
                    return;
                };
                mode.loading = None;
                match result {
                    Ok((doc, blocks)) => {
                        mode.document = Some(doc);
                        mode.pages.insert(page, blocks);
                    }
                    Err(error) => {
                        if mode.document.is_none() {
                            this.text_edit = None;
                            cx.emit(PdfEvent::EditModeChanged);
                        } else {
                            mode.pages.insert(page, Vec::new());
                        }
                        cx.emit(PdfEvent::EditFailed(error));
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn text_save_failed(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.text_edit.as_mut().and_then(|m| m.draft.as_mut()) {
            draft.saving = false;
            cx.notify();
        }
    }

    fn save_block(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.text_edit.as_mut().and_then(|m| m.draft.as_mut()) else {
            return;
        };
        if draft.saving {
            return;
        }
        let text = draft.input.read(cx).value().to_string();
        if text == draft.block.text {
            self.cancel_text_edit(window, cx);
            return;
        }
        draft.saving = true;
        cx.emit(PdfEvent::SaveParagraph {
            paragraph: draft.block.clone(),
            text,
        });
        cx.notify();
    }

    pub(super) fn edit_overlay(
        &self,
        page: usize,
        w: f32,
        h: f32,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let mode = self.text_edit.as_ref()?;
        let style = (self.style)();
        let mut layer = div().absolute().inset_0().occlude();
        for (index, block) in mode.pages.get(&page).into_iter().flatten().enumerate() {
            let r = block.rect;
            let block = block.clone();
            layer = layer.child(
                div()
                    .id((SharedString::from(format!("pdf-block-{page}")), index))
                    .absolute()
                    .left(px(r.x * w - 3.))
                    .top(px(r.y * h - 3.))
                    .w(px(r.w * w + 6.))
                    .h(px(r.h * h + 6.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(Hsla {
                        a: 0.46,
                        ..style.accent
                    })
                    .cursor_pointer()
                    .hover(move |s| s.border_color(style.accent).bg(style.accent_tint()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(mode) = &mut this.text_edit else {
                            return;
                        };
                        if let Some(draft) = &mode.draft {
                            if draft.saving {
                                return;
                            }
                            if draft.input.read(cx).value().as_ref() != draft.block.text.as_str() {
                                draft.input.update(cx, |input, cx| input.focus(window, cx));
                                return;
                            }
                        }
                        let input = cx.new(|cx| TextareaState::new(window, cx));
                        input.update(cx, |state, cx| {
                            state.set_value(block.text.clone(), window, cx);
                            state.focus(window, cx);
                        });
                        mode.draft = Some(Draft {
                            page,
                            block: block.clone(),
                            input,
                            saving: false,
                        });
                        cx.notify();
                    })),
            );
        }
        if let Some(draft) = mode.draft.as_ref().filter(|d| d.page == page) {
            let r = draft.block.rect;
            let width = (r.w * w + 16.).max(190.).min(w);
            let height = (r.h * h + 20.).clamp(56., 320.).min((h - 34.).max(0.));
            let left = (r.x * w - 8.).clamp(0., (w - width).max(0.));
            let top = (r.y * h - 8.).clamp(0., (h - height - 34.).max(0.));
            layer = layer.child(
                div()
                    .id("pdf-block-input")
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(width))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(style.accent)
                    .shadow(style.popover_shadow())
                    .bg(style.surface)
                    .text_color(style.header_fg)
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .capture_action(cx.listener(
                        |this, _: &gpui_kit::base::input::Escape, window, cx| {
                            this.cancel_text_edit(window, cx);
                            cx.stop_propagation();
                        },
                    ))
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        if ev.keystroke.key == "escape" {
                            this.cancel_text_edit(window, cx);
                        } else if ev.keystroke.modifiers.control && ev.keystroke.key == "enter" {
                            this.save_block(window, cx);
                        }
                        cx.stop_propagation();
                    }))
                    .child(
                        Textarea::new(&draft.input)
                            .appearance(false)
                            .text_size(px(16.))
                            .disabled(draft.saving)
                            .h(px(height)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .h(px(32.))
                            .px(px(4.))
                            .gap(px(4.))
                            .child(
                                self.icon_control("pdf-cancel-block", IconName::Close, false)
                                    .folio_tooltip(
                                        "pdf-viewport",
                                        self.tip_text(self.strings.cancel_edit),
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_text_edit(window, cx)
                                    })),
                            )
                            .child(
                                self.icon_control("pdf-save-block", IconName::Check, true)
                                    .folio_tooltip(
                                        "pdf-viewport",
                                        self.tip_text(self.strings.save_text),
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_block(window, cx)
                                    })),
                            ),
                    ),
            );
        }
        Some(layer)
    }
}
