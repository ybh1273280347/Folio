//! Quick DOI / arXiv / URL BibTeX append modal for `.tex` and `.bib` workflows.

use std::rc::Rc;
use std::sync::Arc;

use folio_scholar::{BibtexVariants, Paper};
use gpui_kit::{
    assets::IconName,
    base::{SelectableText, StyledExt},
    component::{
        ActiveTheme as _,
        button::{Button, ButtonVariants},
        input::InputState,
    },
    prelude::FluentBuilder,
    *,
};

use crate::i18n::{common as i18n_common, media as m, scholar as s};
use crate::ui::{
    FolioDropdownMenuExt, FolioMenuItem, RADIUS, SPACING, TextField, with_folio_tooltip,
};

#[derive(Clone, Debug)]
pub(crate) struct FetchedBibCandidate {
    pub(crate) paper: Arc<Paper>,
    pub(crate) variants: BibtexVariants,
    pub(crate) use_arxiv_variant: bool,
}

impl FetchedBibCandidate {
    pub(crate) fn active_bibtex(&self) -> &str {
        if self.use_arxiv_variant {
            &self.variants.arxiv_or_generated
        } else {
            &self.variants.preferred
        }
    }
}

pub(crate) struct BibAddDialogState {
    pub(crate) input: Entity<InputState>,
    pub(crate) fetch_gen: u64,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
    pub(crate) fetched: Option<FetchedBibCandidate>,
    pub(crate) available_bibs: Vec<String>,
    pub(crate) target_bib: String,
    /// When launched from a `.tex` editor, records `(rel_path, cursor_byte_offset)`.
    pub(crate) insert_cite_at: Option<(String, usize)>,
    pub(crate) insert_cite: bool,
    pub(crate) preview_scroll: ScrollHandle,
}

pub(crate) struct BibAddCallbacks {
    pub(crate) on_fetch: Rc<dyn Fn(&mut Window, &mut App)>,
    pub(crate) on_select_variant: Rc<dyn Fn(bool, &mut Window, &mut App)>,
    pub(crate) on_select_target: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub(crate) on_toggle_insert_cite: Rc<dyn Fn(&mut Window, &mut App)>,
    pub(crate) on_confirm: Rc<dyn Fn(&mut Window, &mut App)>,
    pub(crate) on_cancel: Rc<dyn Fn(&mut Window, &mut App)>,
}

pub(crate) fn render_bib_add_modal(
    state: &BibAddDialogState,
    callbacks: BibAddCallbacks,
    cx: &App,
) -> AnyElement {
    let palette = crate::theme::palette();
    let text = gpui_kit::rgb(palette.text);
    let muted = gpui_kit::rgb(palette.muted);
    let accent = gpui_kit::rgb(palette.accent);
    let soft_bg = gpui_kit::rgb(palette.hover);
    let mut code_bg = gpui_kit::rgb(palette.text);
    code_bg.a = if palette.is_dark() { 0.06 } else { 0.035 };
    let mono_font = cx.theme().mono_font_family.clone();
    let chip_active_bg = palette.accent_alpha(if palette.is_dark() { 0.22 } else { 0.14 });
    let err_color = gpui_kit::rgb(if palette.is_dark() { 0xf87171 } else { 0xc53030 });

    let cancel_bg = callbacks.on_cancel.clone();
    let cancel_x = callbacks.on_cancel.clone();
    let cancel_btn = callbacks.on_cancel.clone();
    let fetch_btn = callbacks.on_fetch.clone();
    let confirm_btn = callbacks.on_confirm.clone();
    let toggle_insert = callbacks.on_toggle_insert_cite.clone();

    let can_confirm = state.fetched.is_some() && !state.loading;
    let is_loading = state.loading;
    let has_multiple_bibs = state.available_bibs.len() > 1;
    let target_label = state
        .target_bib
        .rsplit('/')
        .next()
        .unwrap_or(&state.target_bib)
        .to_owned();

    div()
        .id("latex-bib-add-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .bg(hsla(0., 0., 0., if palette.is_dark() { 0.55 } else { 0.32 }))
        .flex()
        .items_center()
        .justify_center()
        .p(SPACING.group)
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| cancel_bg(window, cx))
        .child(
            crate::ui::dialog_surface("latex-bib-add-dialog")
                .w_full()
                .max_w(px(580.))
                .p(SPACING.inset_surface)
                .flex()
                .flex_col()
                .gap(SPACING.stack)
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.stack)
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_semibold()
                                .text_color(text)
                                .child(m::LATEX_BIB_ADD_TITLE.get()),
                        )
                        .child(
                            Button::new("latex-bib-add-close")
                                .ghost()
                                .compact()
                                .size(px(26.))
                                .rounded(RADIUS.chip)
                                .icon(crate::ui::icon(IconName::Close).size(px(14.)))
                                .on_click(move |_, window, cx| cancel_x(window, cx)),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .child(div().flex_1().min_w_0().child(TextField::new(&state.input)))
                        .child(with_folio_tooltip(
                            "latex-bib-add-fetch-tip",
                            "latex-bib-add",
                            if is_loading {
                                m::LATEX_BIB_ADD_FETCHING.get()
                            } else {
                                m::LATEX_BIB_ADD_FETCH.get()
                            },
                            Button::new("latex-bib-add-fetch")
                                .ghost()
                                .compact()
                                .size(px(32.))
                                .rounded(RADIUS.control)
                                .bg(soft_bg)
                                .text_color(text)
                                .when(is_loading, |b| b.opacity(0.45).cursor_default())
                                .icon(
                                    crate::ui::icon(if is_loading {
                                        IconName::RefreshCw
                                    } else {
                                        IconName::Search
                                    })
                                    .size(px(14.5)),
                                )
                                .on_click(move |_, window, cx| {
                                    if !is_loading {
                                        fetch_btn(window, cx);
                                    }
                                }),
                        )),
                )
                .when_some(state.error.clone(), |col, err| {
                    col.child(
                        div()
                            .text_size(px(12.))
                            .text_color(err_color)
                            .child(err),
                    )
                })
                .when_some(state.fetched.as_ref(), |col, cand| {
                    let has_alt = cand.variants.preferred_is_official
                        && cand.variants.preferred != cand.variants.arxiv_or_generated;
                    let use_arxiv = cand.use_arxiv_variant;
                    let bibtex_text = cand.active_bibtex().to_owned();
                    let paper = &cand.paper;
                    let mut meta_parts = Vec::new();
                    let short_authors = paper.short_authors();
                    if !short_authors.is_empty() {
                        meta_parts.push(short_authors);
                    }
                    if let Some(v) = paper.display_venue() {
                        meta_parts.push(v.to_owned());
                    }
                    if let Some(y) = paper.effective_year() {
                        meta_parts.push(y.to_string());
                    }
                    let meta_line = meta_parts.join(" · ");
                    let on_official = callbacks.on_select_variant.clone();
                    let on_arxiv = callbacks.on_select_variant.clone();

                    let mono_font = mono_font.clone();
                    let preview_key = format!(
                        "latex-bib-add-bibtex-{}-{}",
                        paper.paper_key, use_arxiv
                    );

                    col.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_semibold()
                                    .text_color(text)
                                    .child(paper.title.clone()),
                            )
                            .when(!meta_line.is_empty(), |box_div| {
                                box_div.child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(muted)
                                        .child(meta_line),
                                )
                            }),
                    )
                    .when(has_alt, |col| {
                        col.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    Button::new("latex-bib-add-var-official")
                                        .ghost()
                                        .compact()
                                        .h(px(24.))
                                        .px(SPACING.inset_compact)
                                        .rounded(RADIUS.chip)
                                        .bg(if !use_arxiv { chip_active_bg } else { soft_bg.into() })
                                        .when(!use_arxiv, |b| b.text_color(accent))
                                        .text_size(px(11.5))
                                        .label(s::CITE_VARIANT_OFFICIAL.get())
                                        .on_click(move |_, window, cx| on_official(false, window, cx)),
                                )
                                .child(
                                    Button::new("latex-bib-add-var-arxiv")
                                        .ghost()
                                        .compact()
                                        .h(px(24.))
                                        .px(SPACING.inset_compact)
                                        .rounded(RADIUS.chip)
                                        .bg(if use_arxiv { chip_active_bg } else { soft_bg.into() })
                                        .when(use_arxiv, |b| b.text_color(accent))
                                        .text_size(px(11.5))
                                        .label(s::CITE_VARIANT_ARXIV.get())
                                        .on_click(move |_, window, cx| on_arxiv(true, window, cx)),
                                ),
                        )
                    })
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .max_h(px(220.))
                            .rounded(RADIUS.control)
                            .bg(code_bg)
                            .child(
                                div()
                                    .id("latex-bib-add-preview-scroll")
                                    .w_full()
                                    .max_h(px(220.))
                                    .overflow_y_scroll()
                                    .track_scroll(&state.preview_scroll)
                                    .p(SPACING.inset)
                                    .text_size(px(12.5))
                                    .font_family(mono_font)
                                    .text_color(text)
                                    .cursor(CursorStyle::IBeam)
                                    .child(SelectableText::new(
                                        SharedString::from(preview_key),
                                        bibtex_text,
                                    )),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .child(crate::ui::scrollbar_vertical(&state.preview_scroll)),
                            ),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.stack)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.stack)
                                .min_w_0()
                                .child(if has_multiple_bibs {
                                    let bibs = state.available_bibs.clone();
                                    let current = state.target_bib.clone();
                                    let on_target = callbacks.on_select_target.clone();
                                    Button::new("latex-bib-add-target-select")
                                        .ghost()
                                        .compact()
                                        .h(px(26.))
                                        .px(SPACING.inset_compact)
                                        .rounded(RADIUS.chip)
                                        .bg(soft_bg)
                                        .text_size(px(12.))
                                        .text_color(text)
                                        .icon(crate::ui::icon(IconName::FileText).size(px(12.5)))
                                        .label(target_label.clone())
                                        .folio_dropdown_menu(move |mut menu, _, _| {
                                            menu = menu.min_w(px(180.));
                                            for bib in &bibs {
                                                let bib_path = bib.clone();
                                                let is_cur = bib == &current;
                                                let cb = on_target.clone();
                                                let mut item = FolioMenuItem::new(bib.clone());
                                                if is_cur {
                                                    item = item.icon(IconName::Check);
                                                }
                                                menu = menu.item(item.on_click(
                                                    move |_, window, cx| {
                                                        cb(bib_path.clone(), window, cx);
                                                    },
                                                ));
                                            }
                                            menu
                                        })
                                        .into_any_element()
                                } else {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline_tight)
                                        .text_size(px(12.))
                                        .text_color(muted)
                                        .child(
                                            crate::ui::icon(IconName::FileText)
                                                .size(px(12.5))
                                                .text_color(muted),
                                        )
                                        .child(format!(
                                            "{}: {}",
                                            m::LATEX_BIB_ADD_TARGET.get(),
                                            state.target_bib
                                        ))
                                        .into_any_element()
                                })
                                .when(state.insert_cite_at.is_some(), |row| {
                                    let checked = state.insert_cite;
                                    row.child(
                                        div()
                                            .id("latex-bib-add-insert-cite")
                                            .flex()
                                            .items_center()
                                            .gap(SPACING.inline_tight)
                                            .px(px(6.))
                                            .py(px(3.))
                                            .rounded(RADIUS.chip)
                                            .cursor_pointer()
                                            .hover(move |st| st.bg(soft_bg))
                                            .on_click(move |_, window, cx| {
                                                toggle_insert(window, cx);
                                            })
                                            .child(
                                                div()
                                                    .size(px(14.))
                                                    .rounded(px(3.))
                                                    .border_1()
                                                    .border_color(if checked {
                                                        accent
                                                    } else {
                                                        palette.subtle_border().into()
                                                    })
                                                    .when(checked, |b| b.bg(accent))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .when(checked, |b| {
                                                        b.child(
                                                            crate::ui::icon(IconName::Check)
                                                                .size(px(10.))
                                                                .text_color(gpui_kit::rgb(
                                                                    palette.on_accent,
                                                                )),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(text)
                                                    .child(m::LATEX_BIB_ADD_INSERT_CITE.get()),
                                            ),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    crate::ui::button_secondary(
                                        "latex-bib-add-cancel",
                                        i18n_common::CANCEL.get(),
                                    )
                                    .on_click(move |_, window, cx| cancel_btn(window, cx)),
                                )
                                .child(
                                    crate::ui::button_primary(
                                        "latex-bib-add-confirm",
                                        m::LATEX_BIB_ADD_CONFIRM.get(),
                                    )
                                    .when(!can_confirm, |b| b.opacity(0.45).cursor_default())
                                    .on_click(move |_, window, cx| {
                                        if can_confirm {
                                            confirm_btn(window, cx);
                                        }
                                    }),
                                ),
                        ),
                ),
        )
        .into_any_element()
}
