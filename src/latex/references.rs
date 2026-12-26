//! Folio-styled Find All References (Shift+F12) strip and Cross-File Safe Rename (F2) bar.

use super::RenameDialogState;
use crate::ui::{RADIUS, SPACING, TextField};
use folio_latex_core::navigation::{ReferenceSearchResult, RenameableKind};
use gpui_kit::{assets::IconName, base::StyledExt, prelude::FluentBuilder, *};
use std::rc::Rc;

pub(crate) fn render_references_drawer(
    result: &ReferenceSearchResult,
    on_jump: Rc<dyn Fn(String, u32, &mut Window, &mut App)>,
    on_close: Rc<dyn Fn(&mut Window, &mut App)>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let palette = crate::theme::palette();
    let scroll = window
        .use_keyed_state("latex-refs-scroll", cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone();
    let kind_label = match result.kind {
        RenameableKind::Label => crate::i18n::media::LATEX_KIND_LABEL.get(),
        RenameableKind::CitationKey => crate::i18n::media::LATEX_KIND_CITATION.get(),
    };

    let mut rows = div().flex().flex_col().gap(px(2.));
    for (idx, occ) in result.occurrences.iter().enumerate() {
        let path = occ.path.clone();
        let line = occ.line;
        let jump = on_jump.clone();
        rows = rows.child(
            div()
                .id(("latex-ref-occ", idx))
                .px(SPACING.inset_compact)
                .py(px(4.))
                .rounded(RADIUS.chip)
                .cursor_pointer()
                .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                .on_click(move |_, window, cx| jump(path.clone(), line, window, cx))
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .child(
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(RADIUS.chip)
                        .text_size(px(10.))
                        .font_semibold()
                        .text_color(gpui_kit::rgb(if occ.is_definition {
                            palette.accent
                        } else {
                            palette.muted
                        }))
                        .bg(if occ.is_definition {
                            palette.accent_alpha(0.14)
                        } else {
                            gpui_kit::rgb(palette.surface).into()
                        })
                        .child(if occ.is_definition {
                            crate::i18n::media::LATEX_REF_DEF.get()
                        } else {
                            crate::i18n::media::LATEX_REF_USE.get()
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family("Consolas")
                        .text_size(px(11.5))
                        .text_color(gpui_kit::rgb(palette.muted))
                        .child(format!("{}:{}", occ.path, occ.line)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family("Consolas")
                        .text_size(px(11.5))
                        .text_color(gpui_kit::rgb(palette.text))
                        .truncate()
                        .child(occ.preview.clone()),
                ),
        );
    }

    div()
        .id("latex-references-drawer")
        .h(px(190.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .bg(gpui_kit::rgb(palette.surface))
        .border_t_1()
        .border_color(gpui_kit::rgb(palette.divider))
        .child(
            div()
                .h(px(crate::ui::PANE_HEADER_HEIGHT))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .px(SPACING.inset)
                .border_b_1()
                .border_color(gpui_kit::rgb(palette.divider))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .text_xs()
                        .text_color(gpui_kit::rgb(palette.text))
                        .child(format!("{kind_label} `{}`", result.symbol))
                        .child(
                            div()
                                .text_color(gpui_kit::rgb(palette.muted))
                                .child(format!("({})", result.occurrences.len())),
                        ),
                )
                .child(
                    crate::ui::control("close-latex-refs", IconName::Close)
                        .on_click(move |_, window, cx| on_close(window, cx)),
                ),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("latex-refs-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .p(SPACING.inset_compact)
                        .pr(px(16.))
                        .child(rows),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(crate::ui::scrollbar_vertical(&scroll)),
                ),
        )
        .into_any_element()
}

pub(crate) fn render_rename_bar(
    state: &RenameDialogState,
    on_confirm: Rc<dyn Fn(&mut Window, &mut App)>,
    on_cancel: Rc<dyn Fn(&mut Window, &mut App)>,
) -> AnyElement {
    let palette = crate::theme::palette();
    div()
        .id("latex-rename-bar")
        .absolute()
        .top(SPACING.stack_tight)
        .right(SPACING.inset_surface)
        .w(px(360.))
        .p(SPACING.inset_compact)
        .rounded(RADIUS.control)
        .bg(palette.elevated_surface())
        .border_1()
        .border_color(palette.card_border())
        .shadow_md()
        .flex()
        .flex_col()
        .gap(SPACING.inline_tight)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .text_color(gpui_kit::rgb(palette.muted))
                .child(format!(
                    "{} {} `{}`",
                    crate::i18n::media::LATEX_RENAME_TITLE.get(),
                    state.kind_label,
                    state.original
                ))
                .child(
                    crate::ui::control("cancel-latex-rename", IconName::Close)
                        .on_click(move |_, window, cx| on_cancel(window, cx)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .child(div().flex_1().child(TextField::new(&state.input).compact()))
                .child(
                    crate::ui::button_primary(
                        "confirm-latex-rename",
                        crate::i18n::media::LATEX_RENAME_APPLY.get(),
                    )
                    .on_click(move |_, window, cx| on_confirm(window, cx)),
                ),
        )
        .when_some(state.error.clone(), |bar, err| {
            bar.child(
                div()
                    .text_xs()
                    .text_color(gpui_kit::rgb(if palette.is_dark() { 0xf87171 } else { 0xc53030 }))
                    .child(err),
            )
        })
        .into_any_element()
}
