use super::{TranslateDictEntry, default_target_lang, lang_label, provider::translate_google_then_baidu};
use crate::{
    model::TranslateSettings,
    theme::color as rgb,
    ui::{result_popover, RADIUS, SPACING},
};
use gpui_kit::{
    assets::IconName,
    base::{SelectableText, StyledExt},
    prelude::FluentBuilder,
    *,
};
use std::time::Duration;

impl gpui::Global for TranslateSettings {}

pub struct TranslatePopover {
    open: bool,
    provider: &'static str,
    source_text: String,
    translated_text: String,
    dict: Vec<TranslateDictEntry>,
    detected_lang: String,
    target_lang: &'static str,
    loading: bool,
    error: Option<String>,
    copied: bool,
    hovered: bool,
    anchor: Option<Point<Pixels>>,
    request_id: u64,
    task: Task<()>,
    copy_task: Task<()>,
}

impl Default for TranslatePopover {
    fn default() -> Self {
        Self {
            open: false,
            provider: "",
            source_text: String::new(),
            translated_text: String::new(),
            dict: Vec::new(),
            detected_lang: String::new(),
            target_lang: "zh",
            loading: false,
            error: None,
            copied: false,
            hovered: false,
            anchor: None,
            request_id: 0,
            task: Task::ready(()),
            copy_task: Task::ready(()),
        }
    }
}

impl TranslatePopover {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn is_hovered(&self) -> bool {
        self.hovered
    }

    pub fn dismiss(&mut self) {
        self.open = false;
        self.hovered = false;
        self.loading = false;
        self.error = None;
        self.copied = false;
        self.request_id = self.request_id.wrapping_add(1);
        self.task = Task::ready(());
    }

    pub fn open_and_translate<T: 'static>(
        owner: &mut T,
        text: String,
        anchor: Option<Point<Pixels>>,
        cx: &mut Context<T>,
        get_mut: fn(&mut T) -> &mut TranslatePopover,
    ) {
        let trimmed = text.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let target_lang = default_target_lang(&trimmed);
        {
            let pop = get_mut(owner);
            pop.open = true;
            pop.provider = "";
            pop.source_text = trimmed;
            pop.translated_text.clear();
            pop.dict.clear();
            pop.detected_lang.clear();
            pop.target_lang = target_lang;
            pop.error = None;
            pop.copied = false;
            pop.anchor = anchor;
        }
        Self::run_request(owner, cx, get_mut);
    }

    fn switch_target<T: 'static>(
        owner: &mut T,
        target: &'static str,
        cx: &mut Context<T>,
        get_mut: fn(&mut T) -> &mut TranslatePopover,
    ) {
        {
            let pop = get_mut(owner);
            if pop.target_lang == target && !pop.loading && pop.error.is_none() {
                return;
            }
            pop.target_lang = target;
            pop.copied = false;
        }
        Self::run_request(owner, cx, get_mut);
    }

    fn run_request<T: 'static>(
        owner: &mut T,
        cx: &mut Context<T>,
        get_mut: fn(&mut T) -> &mut TranslatePopover,
    ) {
        let (req_id, source, target) = {
            let pop = get_mut(owner);
            pop.request_id = pop.request_id.wrapping_add(1);
            pop.loading = true;
            pop.error = None;
            (pop.request_id, pop.source_text.clone(), pop.target_lang)
        };
        let settings = cx.global::<TranslateSettings>().clone();
        cx.notify();

        let task_bg = cx
            .background_executor()
            .spawn(async move { translate_google_then_baidu(&source, target, &settings) });
        let task = cx.spawn(async move |this, cx| {
            let outcome = task_bg.await;
            let _ = this.update(cx, |owner, cx| {
                let pop = get_mut(owner);
                if !pop.open || pop.request_id != req_id {
                    return;
                }
                pop.loading = false;
                match outcome {
                    Ok(res) => {
                        pop.provider = res.provider;
                        pop.translated_text = res.translated;
                        pop.detected_lang = res.detected_lang;
                        pop.dict = res.dict;
                        pop.error = None;
                    }
                    Err(err) => {
                        pop.provider = "";
                        pop.error = Some(err);
                    }
                }
                cx.notify();
            });
        });
        get_mut(owner).task = task;
    }

    fn copy_result<T: 'static>(
        owner: &mut T,
        cx: &mut Context<T>,
        get_mut: fn(&mut T) -> &mut TranslatePopover,
    ) {
        let text = get_mut(owner).translated_text.clone();
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let pop = get_mut(owner);
        pop.copied = true;
        cx.notify();

        pop.copy_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1400))
                .await;
            let _ = this.update(cx, |owner, cx| {
                get_mut(owner).copied = false;
                cx.notify();
            });
        });
    }

    pub fn render<T: 'static>(
        &self,
        id_prefix: &'static str,
        font_family: Option<&str>,
        font_size: Option<u8>,
        pane_size: Option<Size<Pixels>>,
        window: &mut Window,
        cx: &mut Context<T>,
        get_mut: fn(&mut T) -> &mut TranslatePopover,
    ) -> Option<AnyElement> {
        if !self.open {
            return None;
        }
        let source_scroll = window
            .use_keyed_state(
                ("translate-source-scroll", cx.entity_id()),
                cx,
                |_, _| ScrollHandle::new(),
            )
            .read(cx)
            .clone();
        let body_scroll = window
            .use_keyed_state(
                ("translate-body-scroll", cx.entity_id()),
                cx,
                |_, _| ScrollHandle::new(),
            )
            .read(cx)
            .clone();

        let explicit_font = font_family.map(crate::ui::sans_font);
        let base_size = (font_size.unwrap_or(14) as f32).clamp(12.0, 18.0);
        let title_size = (base_size - 1.5).max(11.0);
        let small_size = (base_size - 2.0).max(11.0);

        let lang_part = if !self.detected_lang.is_empty() {
            format!(
                "{} → {}",
                lang_label(&self.detected_lang),
                lang_label(self.target_lang)
            )
        } else {
            crate::i18n::media::translate_auto_arrow(&lang_label(self.target_lang))
        };
        let lang_badge = if self.provider.is_empty() {
            lang_part
        } else {
            format!("{} · {lang_part}", self.provider)
        };

        let target_pills = [("zh", "中"), ("en", "EN")]
            .into_iter()
            .map(|(code, label)| {
                let active = self.target_lang == code;
                div()
                    .id(SharedString::from(format!("{id_prefix}-tl-{code}")))
                    .px(SPACING.inset_compact)
                    .h(px(20.))
                    .rounded(RADIUS.chip)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(small_size))
                    .when(active, |s| {
                        s.bg(rgb(0x52769a))
                            .text_color(crate::theme::on_accent())
                            .font_medium()
                    })
                    .when(!active, |s| {
                        s.bg(rgb(0xf2f3f5))
                            .text_color(rgb(0x5b5b58))
                            .hover(|h| h.bg(rgb(0xe5e6eb)))
                            .active(|a| a.bg(rgb(crate::ui::PRESSED_BG)))
                    })
                    .child(label)
                    .on_click(cx.listener(move |owner, _, _, cx| {
                        Self::switch_target(owner, code, cx, get_mut);
                    }))
            });

        let header = result_popover::header(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(title_size))
                            .font_semibold()
                            .text_color(rgb(0x37352f))
                            .flex_shrink_0()
                            .child(crate::i18n::media::TRANSLATE_TITLE.get()),
                    )
                    .child(
                        div()
                            .px(SPACING.inset_compact)
                            .py(SPACING.inline_tight)
                            .rounded(RADIUS.chip)
                            .bg(rgb(0xf7f7f5))
                            .border_1()
                            .border_color(rgb(0xe8e7e3))
                            .text_size(px(small_size))
                            .text_color(rgb(0x787774))
                            .truncate()
                            .child(lang_badge),
                    ),
                div()
                    .children(target_pills)
                    .child(
                        div()
                            .w(px(1.))
                            .h(px(14.))
                            .mx(SPACING.inline_tight)
                            .bg(gpui_kit::rgb(crate::theme::palette().divider)),
                    )
                    .child(
                        result_popover::button(
                                SharedString::from(format!("{id_prefix}-copy")),
                                if self.copied { IconName::Check } else { IconName::Copy },
                                if self.copied {
                                    crate::i18n::media::TRANSLATE_COPIED.get()
                                } else {
                                    crate::i18n::media::TRANSLATE_COPY.get()
                                },
                            )
                            .when(self.copied, |s| s.text_color(rgb(0x1677ff)))
                            .on_click(cx.listener(move |owner, _, _, cx| {
                                Self::copy_result(owner, cx, get_mut);
                            })),
                    )
                    .child(
                        result_popover::button(
                                SharedString::from(format!("{id_prefix}-close")),
                                IconName::Close,
                                crate::i18n::media::TRANSLATE_CLOSE_ESC.get(),
                            )
                            .on_click(cx.listener(move |owner, _, _, cx| {
                                get_mut(owner).dismiss();
                                cx.notify();
                            })),
                    ),
            );

        let source_box = div()
            .relative()
            .child(
                div()
                    .id(SharedString::from(format!("{id_prefix}-source")))
                    .max_h(px(68.))
                    .overflow_y_scroll()
                    .track_scroll(&source_scroll)
                    .pl(SPACING.inset)
                    .pr(px(16.))
                    .py(SPACING.stack_tight)
                    .rounded(RADIUS.chip)
                    .bg(rgb(0xf7f7f5))
                    .border_1()
                    .border_color(rgb(0xefeeea))
                    .text_size(px(small_size))
                    .line_height(relative(1.45))
                    .text_color(rgb(0x787774))
                    .cursor(CursorStyle::IBeam)
                    .child(SelectableText::new(
                        SharedString::from(format!("{id_prefix}-source-text-{}", self.request_id)),
                        self.source_text.clone(),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(crate::ui::scrollbar_vertical_popover(&source_scroll)),
            );

        let body = result_popover::body(
            SharedString::from(format!("{id_prefix}-body")),
            &body_scroll,
            div()
            .when(self.loading, |box_| {
                box_.child(
                    div()
                        .py(SPACING.stack_tight)
                        .text_size(px(base_size))
                        .text_color(rgb(0x787774))
                        .child(crate::i18n::media::TRANSLATE_LOADING.get()),
                )
            })
            .when(!self.loading && self.error.is_some(), |box_| {
                let err = self.error.clone().unwrap_or_default();
                box_.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACING.inline)
                        .py(SPACING.inline_tight)
                        .child(
                            div()
                                .text_size(px(small_size))
                                .line_height(relative(1.45))
                                .text_color(rgb(0xd93025))
                                .child(err),
                        )
                        .child(
                            div().flex().child(
                                crate::ui::button_secondary(
                                    SharedString::from(format!("{id_prefix}-retry")),
                                    crate::i18n::common::RETRY.get(),
                                )
                                .on_click(cx.listener(move |owner, _, _, cx| {
                                    Self::run_request(owner, cx, get_mut);
                                })),
                            ),
                        ),
                )
            })
                    .when(!self.loading && self.error.is_none(), |box_| {
                        let req_id = self.request_id;
                let target_lang = self.target_lang;
                box_.child(
                    div()
                        .text_size(px(base_size))
                        .line_height(relative(1.55))
                        .text_color(rgb(0x1f2328))
                        .cursor(CursorStyle::IBeam)
                        .child(SelectableText::new(
                            SharedString::from(format!(
                                "{id_prefix}-result-text-{req_id}-{target_lang}"
                            )),
                            self.translated_text.clone(),
                        )),
                )
                .when(!self.dict.is_empty(), |box_| {
                    box_.child(div().h(px(1.)).bg(gpui_kit::rgb(crate::theme::palette().divider))).child(
                        div().flex().flex_col().gap(SPACING.inline_tight).children(
                            self.dict.iter().enumerate().map(|(idx, entry)| {
                                div()
                                    .flex()
                                    .items_start()
                                    .gap(SPACING.inline)
                                    .text_size(px(small_size))
                                    .line_height(relative(1.45))
                                    .when(!entry.pos.is_empty(), |row| {
                                        row.child(
                                            div()
                                                .px(SPACING.inline_tight)
                                                .rounded(RADIUS.chip)
                                                .bg(rgb(0xf2f3f5))
                                                .text_color(rgb(0x5b5b58))
                                                .flex_shrink_0()
                                                .child(entry.pos.clone()),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_color(rgb(0x4b4a45))
                                            .cursor(CursorStyle::IBeam)
                                            .child(SelectableText::new(
                                                SharedString::from(format!(
                                                    "{id_prefix}-dict-{req_id}-{target_lang}-{idx}"
                                                )),
                                                entry.terms.join("；"),
                                            )),
                                    )
                            }),
                        ),
                    )
                })
            })
        );

        let card = result_popover::card(id_prefix)
            .when_some(explicit_font, |s, f| s.font_family(f))
            .text_size(px(base_size))
            .on_hover(cx.listener(move |owner, hovered: &bool, _, _| {
                get_mut(owner).hovered = *hovered;
            }))
            .child(header)
            .child(source_box)
            .child(body);

        Some(result_popover::place(id_prefix, card, self.anchor, pane_size))
    }
}
