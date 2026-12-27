use crate::{
    i18n::{common, media},
    theme::color as rgb,
    ui::{SPACING, result_popover},
};
use gpui_kit::{
    assets::IconName,
    base::{SelectableText, StyledExt},
    prelude::FluentBuilder,
    *,
};
use std::time::Duration;

pub enum OcrEvent {
    Dismiss,
}

pub struct OcrPopover {
    anchor: Point<Pixels>,
    result: Option<Result<SharedString, String>>,
    scroll: ScrollHandle,
    copied: bool,
    _recognition: Task<()>,
    copy_feedback: Task<()>,
}

impl EventEmitter<OcrEvent> for OcrPopover {}

impl OcrPopover {
    pub fn new(
        anchor: Point<Pixels>,
        task: Task<Result<String, String>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let recognition = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.result = Some(result.map(SharedString::from));
                cx.notify();
            });
        });
        Self {
            anchor,
            result: None,
            scroll: ScrollHandle::new(),
            copied: false,
            _recognition: recognition,
            copy_feedback: Task::ready(()),
        }
    }
}

impl Render for OcrPopover {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut actions = div();
        let content = div().text_size(px(14.)).line_height(relative(1.55));
        let content = match &self.result {
            None => content
                .py(SPACING.stack_tight)
                .text_color(rgb(0x787774))
                .child(media::OCR_LOADING.get()),
            Some(Err(error)) => content.text_color(rgb(0xd93025)).child(error.clone()),
            Some(Ok(text)) if text.trim().is_empty() => content.child(media::OCR_EMPTY.get()),
            Some(Ok(text)) => {
                let (icon, tip) = if self.copied {
                    (IconName::Check, common::COPIED)
                } else {
                    (IconName::Copy, common::COPY)
                };
                let copy = text.clone();
                actions = actions.child(
                    result_popover::button("ocr-copy", icon, tip.get())
                        .when(self.copied, |s| s.text_color(rgb(0x1677ff)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()));
                            this.copied = true;
                            this.copy_feedback = cx.spawn(async move |this, cx| {
                                cx.background_executor()
                                    .timer(Duration::from_millis(1400))
                                    .await;
                                let _ = this.update(cx, |this, cx| {
                                    this.copied = false;
                                    cx.notify();
                                });
                            });
                            cx.notify();
                        })),
                );
                content
                    .text_color(rgb(0x1f2328))
                    .cursor(CursorStyle::IBeam)
                    .child(SelectableText::new("ocr-text", text.clone()))
            }
        };
        let header = result_popover::header(
            div()
                .text_size(px(12.5))
                .font_semibold()
                .text_color(rgb(0x37352f))
                .child(media::OCR_TITLE.get()),
            actions.child(
                result_popover::button("ocr-close", IconName::Close, common::CLOSE.get())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(OcrEvent::Dismiss))),
            ),
        );
        let card = result_popover::card("ocr")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(result_popover::body("ocr-body", &self.scroll, content));
        result_popover::place("ocr", card, Some(self.anchor), None)
    }
}
