use super::*;
use gpui_kit::component::ActiveTheme as _;

impl ScholarPane {
    pub(super) fn render_selection_toolbar(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let sel = self.selection_toolbar.as_ref()?;
        let hover_bg = gpui_kit::rgb(palette.hover);
        let text_color = gpui_kit::rgb(palette.text);
        let translate_text = sel.text.clone();
        let copy_text = sel.text.clone();
        let translate_anchor = sel.translate_anchor;

        let pill = div()
            .id("scholar-sel-pill")
            .px(px(4.))
            .py(px(3.))
            .rounded(RADIUS.card)
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.popover_shadow())
            .flex()
            .items_center()
            .gap(px(2.))
            .occlude()
            .keep_text_selection("scholar-sel-keep")
            .on_hover(cx.listener(|pane, hovered: &bool, _, _| {
                pane.selection_toolbar_hovered = *hovered;
            }))
            .child(
                div()
                    .id("scholar-sel-translate")
                    .size(px(26.))
                    .rounded(RADIUS.chip)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(text_color)
                    .hover(move |s| s.bg(hover_bg))
                    .folio_tooltip("scholar-selection", i18n_media::TRANSLATE_TITLE.get())
                    .on_click(cx.listener(move |pane, _, _, cx| {
                        pane.selection_toolbar = None;
                        pane.selection_toolbar_hovered = false;
                        TranslatePopover::open_and_translate(
                            pane,
                            translate_text.clone(),
                            Some(translate_anchor),
                            cx,
                            |this| &mut this.translate,
                        );
                    }))
                    .child(crate::ui::icon(IconName::Languages).size(px(14.))),
            )
            .child(
                div()
                    .id("scholar-sel-copy")
                    .size(px(26.))
                    .rounded(RADIUS.chip)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(text_color)
                    .hover(move |s| s.bg(hover_bg))
                    .folio_tooltip("scholar-selection", i18n_common::COPY.get())
                    .on_click(cx.listener(move |pane, _, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                        pane.selection_toolbar = None;
                        pane.selection_toolbar_hovered = false;
                        TextSelection::clear(window, cx);
                        cx.notify();
                    }))
                    .child(crate::ui::icon(IconName::Copy).size(px(13.5))),
            );

        let pos = point(
            (sel.pill_anchor.x - px(32.)).max(px(12.)),
            (sel.pill_anchor.y - px(40.)).max(px(8.)),
        );
        Some(
            deferred(
                anchored()
                    .position(pos)
                    .child(crate::ui::popover_enter(
                        pill,
                        "scholar-sel-pill-pop",
                        crate::ui::PopoverDirection::Up,
                    )),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    pub(super) fn render_cite_modal(
        &self,
        modal: &CiteModalState,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let border = fg_alpha(palette.border, if palette.is_dark() { 0.8 } else { 0.9 });
        let code_bg = fg_alpha(palette.text, if palette.is_dark() { 0.06 } else { 0.035 });
        let chip_active_bg = fg_alpha(palette.accent, if palette.is_dark() { 0.2 } else { 0.12 });
        let soft_bg = fg_alpha(palette.text, if palette.is_dark() { 0.07 } else { 0.05 });

        let has_alt = modal.variants.preferred_is_official
            && modal.variants.preferred != modal.variants.arxiv_or_generated;
        let bibtex_text = if has_alt && modal.use_arxiv_variant {
            modal.variants.arxiv_or_generated.clone()
        } else {
            modal.variants.preferred.clone()
        };
        let is_copied = self
            .copied_bibtex
            .as_ref()
            .is_some_and(|(k, _)| k == &modal.paper_key);

        let copy_key = modal.paper_key.clone();
        let copy_content = bibtex_text.clone();

        div()
            .id("scholar-cite-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(hsla(0., 0., 0., if palette.is_dark() { 0.55 } else { 0.32 }))
            .flex()
            .items_center()
            .justify_center()
            .p(SPACING.group)
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|pane, _, _, cx| {
                pane.close_cite_modal(cx);
            }))
            .child(
                div()
                    .id("scholar-cite-dialog")
                    .w_full()
                    .max_w(px(620.))
                    .p(SPACING.inset_surface)
                    .rounded(RADIUS.card)
                    .bg(gpui_kit::rgb(palette.surface))
                    .border_1()
                    .border_color(border)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(SPACING.stack)
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(SPACING.stack)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .font_semibold()
                                            .text_color(text)
                                            .child(s::CITE_MODAL_TITLE.get()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(muted)
                                            .text_ellipsis()
                                            .child(modal.paper_title.clone()),
                                    ),
                            )
                            .child(
                                Button::new("scholar-cite-close")
                                    .ghost()
                                    .compact()
                                    .size(px(26.))
                                    .rounded(RADIUS.chip)
                                    .icon(crate::ui::icon(IconName::Close).size(px(14.)))
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.close_cite_modal(cx);
                                    })),
                            ),
                    )
                    .when(has_alt, |col| {
                        col.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    Button::new("scholar-cite-var-official")
                                        .ghost()
                                        .compact()
                                        .h(px(26.))
                                        .px(SPACING.inset_compact)
                                        .rounded(RADIUS.chip)
                                        .bg(if !modal.use_arxiv_variant {
                                            chip_active_bg
                                        } else {
                                            soft_bg
                                        })
                                        .when(!modal.use_arxiv_variant, |b| b.text_color(accent))
                                        .text_size(px(12.))
                                        .label(s::CITE_VARIANT_OFFICIAL.get())
                                        .on_click(cx.listener(|pane, _, _, cx| {
                                            if let Some(m) = pane.cite_modal.as_mut() {
                                                m.use_arxiv_variant = false;
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("scholar-cite-var-arxiv")
                                        .ghost()
                                        .compact()
                                        .h(px(26.))
                                        .px(SPACING.inset_compact)
                                        .rounded(RADIUS.chip)
                                        .bg(if modal.use_arxiv_variant {
                                            chip_active_bg
                                        } else {
                                            soft_bg
                                        })
                                        .when(modal.use_arxiv_variant, |b| b.text_color(accent))
                                        .text_size(px(12.))
                                        .label(s::CITE_VARIANT_ARXIV.get())
                                        .on_click(cx.listener(|pane, _, _, cx| {
                                            if let Some(m) = pane.cite_modal.as_mut() {
                                                m.use_arxiv_variant = true;
                                                cx.notify();
                                            }
                                        })),
                                ),
                        )
                    })
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .max_h(px(280.))
                            .rounded(RADIUS.control)
                            .bg(code_bg)
                            .border_1()
                            .border_color(border)
                            .child(
                                div()
                                    .id("scholar-cite-bibtex-scroll")
                                    .w_full()
                                    .max_h(px(280.))
                                    .overflow_y_scroll()
                                    .track_scroll(&self.cite_scroll)
                                    .p(SPACING.inset)
                                    .text_size(px(12.5))
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_color(text)
                                    .cursor(CursorStyle::IBeam)
                                    .child(SelectableText::new(
                                        SharedString::from(format!(
                                            "scholar-cite-bibtex-{}-{}",
                                            modal.paper_key, modal.use_arxiv_variant
                                        )),
                                        bibtex_text,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Button::new("scholar-cite-copy")
                                    .ghost()
                                    .compact()
                                    .h(px(30.))
                                    .px(SPACING.inset)
                                    .rounded(RADIUS.control)
                                    .bg(if is_copied {
                                        fg_alpha(0x22c55e, 0.14)
                                    } else {
                                        chip_active_bg
                                    })
                                    .text_size(px(12.5))
                                    .text_color(if is_copied {
                                        gpui_kit::rgb(0x22c55e)
                                    } else {
                                        accent
                                    })
                                    .icon(
                                        crate::ui::icon(if is_copied {
                                            IconName::Check
                                        } else {
                                            IconName::Copy
                                        })
                                        .size(px(13.)),
                                    )
                                    .label(if is_copied {
                                        s::BTN_COPIED.get()
                                    } else {
                                        s::BTN_COPY_BIBTEX.get()
                                    })
                                    .on_click(cx.listener(move |pane, _, _, cx| {
                                        pane.copy_bibtex(
                                            copy_key.clone(),
                                            copy_content.clone(),
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}
