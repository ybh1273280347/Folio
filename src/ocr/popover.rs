use crate::{
    i18n::{common, media, workspace},
    theme::color as rgb,
    ui::{SPACING, result_popover},
};
use gpui_kit::{
    assets::IconName,
    base::{
        SelectableText, StyledExt,
        text::{MarkdownExtensions, TextView},
    },
    prelude::FluentBuilder,
    *,
};
use std::time::Duration;

pub enum OcrEvent {
    Dismiss,
    AskAi {
        text: SharedString,
        anchor: Point<Pixels>,
    },
}

pub struct OcrPopover {
    anchor: Point<Pixels>,
    result: Option<Result<SharedString, String>>,
    extensions: MarkdownExtensions,
    markdown: SharedString,
    show_source: bool,
    plain: bool,
    hovered: bool,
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
        extensions: MarkdownExtensions,
        cx: &mut Context<Self>,
    ) -> Self {
        let preview = cx.background_executor().spawn(async move {
            task.await.map(|text| {
                let normalized = markdown_editor::normalize_math(&text);
                // GFM collapses plain OCR line breaks and cannot represent merged cells.
                let show_source = text.to_ascii_lowercase().contains("<table")
                    || (text.contains('\n') && !normalized.contains('$') && {
                        use markdown::mdast::Node;
                        let tree = markdown::to_mdast(&normalized, &markdown::ParseOptions::gfm())
                            .expect("GFM without MDX is infallible");
                        matches!(tree, Node::Root(root) if root.children.iter().all(|node|
                            matches!(node, Node::Paragraph(p) if matches!(p.children.as_slice(), [Node::Text(_)]))
                        ))
                    });
                (text, normalized, show_source)
            })
        });
        let recognition = cx.spawn(async move |this, cx| {
            let result = preview.await;
            let _ = this.update(cx, |this, cx| {
                this.result = Some(result.map(|(text, normalized, show_source)| {
                    this.markdown = normalized.into();
                    this.show_source = show_source;
                    text.into()
                }));
                cx.notify();
            });
        });
        Self {
            anchor,
            result: None,
            extensions,
            markdown: SharedString::default(),
            show_source: false,
            plain: false,
            hovered: false,
            scroll: ScrollHandle::new(),
            copied: false,
            _recognition: recognition,
            copy_feedback: Task::ready(()),
        }
    }

    /// Lightweight plain-text OCR popover (copy + close, without Markdown preview or Ask AI).
    pub fn new_plain(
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
            extensions: MarkdownExtensions::default(),
            markdown: SharedString::default(),
            show_source: true,
            plain: true,
            hovered: false,
            scroll: ScrollHandle::new(),
            copied: false,
            _recognition: recognition,
            copy_feedback: Task::ready(()),
        }
    }

    pub fn is_hovered(&self) -> bool {
        self.hovered
    }
}

impl Render for OcrPopover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                if !self.plain {
                    let quote = text.clone();
                    actions = actions.child(
                        result_popover::button(
                            "ocr-ask-ai",
                            IconName::Sparkles,
                            media::PDF_ASK_AI.get(),
                        )
                        .on_click(cx.listener(move |_, _, window, cx| {
                            cx.emit(OcrEvent::AskAi {
                                text: quote.clone(),
                                anchor: window.mouse_position(),
                            });
                        })),
                    );
                    let (icon, tip) = if self.show_source {
                        (IconName::Eye, workspace::PREVIEW_TITLE)
                    } else {
                        (IconName::Code, workspace::TOOLTIP_SWITCH_SOURCE)
                    };
                    actions = actions.child(
                        result_popover::button("ocr-source", icon, tip.get()).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.show_source = !this.show_source;
                                this.scroll.set_offset(Point::default());
                                cx.notify();
                            }),
                        ),
                    );
                }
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
                let content = content.text_color(rgb(0x1f2328));
                if self.show_source {
                    content
                        .cursor(CursorStyle::IBeam)
                        .child(SelectableText::new("ocr-text", text.clone()))
                } else {
                    content.child(
                        div().w_full().min_w_0().flex_shrink_0().child(
                            TextView::markdown("ocr-preview", self.markdown.clone())
                                .selectable(true)
                                .markdown_extensions(self.extensions.clone())
                                .style(crate::annotations::ui::annotation_markdown_style(cx))
                                .text_size(px(14.)),
                        ),
                    )
                }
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
            .w(px(432.).min(window.viewport_size().width - px(16.)))
            .on_hover(cx.listener(|this, hovered: &bool, _, _| this.hovered = *hovered))
            .child(header)
            .child(result_popover::body("ocr-body", &self.scroll, content));
        result_popover::place("ocr", card, Some(self.anchor), None)
    }
}
