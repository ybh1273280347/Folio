use super::*;
use folio_pdf::edit::Paragraph;
use std::sync::Arc;

pub(super) struct Draft {
    anchor: Point<Pixels>,
    paragraph: Arc<Paragraph>,
    input: Entity<TextareaState>,
    saving: bool,
}

impl PdfPane {
    pub(super) fn open_text_edit(
        &mut self,
        document: Arc<folio_pdf::Document>,
        page: usize,
        rects: Vec<NormRect>,
        selected: String,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.text_edit.is_some() {
            return;
        }
        self.ocr = None;
        self.translate.dismiss();
        let task = cx.background_executor().spawn(async move {
            let result = Paragraph::locate(&document, page, &rects, &selected);
            (result, selected)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (result, selected) = task.await;
            let _ = this.update_in(cx, |pane, window, cx| {
                if !pane.visible || pane.text_edit.is_some() {
                    return;
                }
                let paragraph = match result {
                    Ok(p) => Arc::new(p),
                    Err(error) => return cx.emit(PdfPaneEvent::SaveFailed(error)),
                };
                let input = cx.new(|cx| TextareaState::new(window, cx));
                input.update(cx, |state, cx| {
                    state.set_value(paragraph.text.clone(), window, cx);
                    state.focus(window, cx);
                    let mut hits = paragraph.text.match_indices(selected.trim());
                    if let Some((at, value)) = hits.next()
                        && hits.next().is_none()
                    {
                        state.set_selected_range(at..at + value.len(), cx);
                    }
                });
                pane.text_edit = Some(Draft {
                    anchor,
                    paragraph,
                    input,
                    saving: false,
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn save_text_edit(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.text_edit else {
            return;
        };
        if draft.saving {
            return;
        }
        let text = draft.input.read(cx).value().to_string();
        if draft.paragraph.text == text {
            self.text_edit = None;
            cx.notify();
            return;
        }
        draft.saving = true;
        draft
            .input
            .update(cx, |state, cx| state.set_disabled(true, cx));
        cx.notify();
        let paragraph = draft.paragraph.clone();
        let path = self.path.clone();
        let task = cx.background_executor().spawn(async move {
            let next = paragraph.rewrite(&text)?;
            crate::files::replace_pdf(&path, &paragraph.original, &next)
                .map_err(|e| e.to_string())?;
            Ok::<_, String>((path, next))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |pane, cx| {
                match result {
                    Ok((path, bytes)) => {
                        pane.text_edit = None;
                        if let Some(view) = &pane.view {
                            view.update(cx, |v, cx| v.replace_bytes(bytes, cx));
                        }
                        cx.emit(PdfPaneEvent::TextSaved(path));
                    }
                    Err(error) => {
                        if let Some(draft) = &mut pane.text_edit {
                            draft.saving = false;
                            draft
                                .input
                                .update(cx, |state, cx| state.set_disabled(false, cx));
                        }
                        cx.emit(PdfPaneEvent::SaveFailed(error));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_text_edit(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let draft = self.text_edit.as_ref()?;
        let card = ui::popover_card("pdf-text-edit")
            .w(px(388.))
            .p(ui::SPACING.inset)
            .flex()
            .flex_col()
            .gap(ui::SPACING.inline)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape"
                    && this.text_edit.as_ref().is_some_and(|d| !d.saving)
                {
                    this.text_edit = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                ui::TextAreaField::new(&draft.input)
                    .h(px(96.))
                    .text_size(px(14.)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(ui::SPACING.inline)
                    .when(!draft.saving, |row| {
                        row.child(
                            ui::button("pdf-text-cancel", crate::i18n::common::CANCEL.get())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.text_edit = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            ui::button_primary(
                                "pdf-text-save",
                                crate::i18n::media::PDF_SAVE_TEXT.get(),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.save_text_edit(cx))),
                        )
                    })
                    .when(draft.saving, |row| row.child("…")),
            );
        Some(
            deferred(
                anchored()
                    .position(draft.anchor + point(px(8.), px(8.)))
                    .child(ui::popover_enter(
                        card,
                        "pdf-text-pop",
                        ui::PopoverDirection::Down,
                    )),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}
