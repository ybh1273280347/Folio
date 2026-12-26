//! Unified left navigation panel for LaTeX documents (Outline + Floats),
//! adhering to Folio's `FrontExperience.md` first-class document navigation grammar.

use super::LatexNavTab;
use crate::ui::{RADIUS, SPACING};
use folio_latex_core::index::{LabelKind, ProjectIndex};
use gpui_kit::{base::StyledExt, prelude::FluentBuilder, *};
use std::rc::Rc;

pub(crate) const NAV_PANEL_WIDTH: f32 = 240.0;

pub(crate) struct NavPanelCallbacks {
    pub(crate) on_select_tab: Rc<dyn Fn(LatexNavTab, &mut Window, &mut App)>,
    pub(crate) on_jump: Rc<dyn Fn(String, u32, &mut Window, &mut App)>,
    pub(crate) on_insert_ref: Rc<dyn Fn(String, &mut Window, &mut App)>,
}

pub(crate) fn render(
    index: &ProjectIndex,
    active_file: &str,
    active_line: u32,
    tab: LatexNavTab,
    cb: NavPanelCallbacks,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let palette = crate::theme::palette();
    let scroll = window
        .use_keyed_state("latex-nav-scroll", cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone();

    let active_pill_bg = if palette.is_dark() {
        gpui_kit::rgb(palette.selection)
    } else {
        gpui_kit::rgb(palette.hover)
    };

    let floats: Vec<_> = index
        .labels
        .iter()
        .filter(|l| {
            matches!(
                l.kind,
                LabelKind::Figure | LabelKind::Table | LabelKind::Algorithm
            )
        })
        .collect();

    let on_outline = cb.on_select_tab.clone();
    let on_floats = cb.on_select_tab.clone();

    let content: AnyElement = match tab {
        LatexNavTab::Outline => render_outline_list(index, active_file, active_line, &cb),
        LatexNavTab::Floats => render_floats_list(&floats, &cb),
    };

    div()
        .id("latex-nav-panel")
        .w(px(NAV_PANEL_WIDTH))
        .flex_shrink_0()
        .h_full()
        .flex()
        .flex_col()
        .bg(gpui_kit::rgb(palette.surface))
        .border_r_1()
        .border_color(gpui_kit::rgb(palette.divider))
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(SPACING.inline_tight)
                .px(SPACING.inset_compact)
                .py(SPACING.stack_tight)
                .border_b_1()
                .border_color(gpui_kit::rgb(palette.divider))
                .child(
                    div()
                        .id("latex-nav-tab-outline")
                        .px(SPACING.inset_compact)
                        .py(px(3.))
                        .rounded(RADIUS.chip)
                        .cursor_pointer()
                        .text_xs()
                        .when(tab == LatexNavTab::Outline, |d| {
                            d.bg(active_pill_bg).font_medium()
                        })
                        .text_color(gpui_kit::rgb(if tab == LatexNavTab::Outline {
                            palette.text
                        } else {
                            palette.muted
                        }))
                        .on_click(move |_, window, cx| {
                            on_outline(LatexNavTab::Outline, window, cx)
                        })
                        .child(format!(
                            "{} ({})",
                            crate::i18n::media::LATEX_NAV_OUTLINE.get(),
                            index.headings.len()
                        )),
                )
                .child(
                    div()
                        .id("latex-nav-tab-floats")
                        .px(SPACING.inset_compact)
                        .py(px(3.))
                        .rounded(RADIUS.chip)
                        .cursor_pointer()
                        .text_xs()
                        .when(tab == LatexNavTab::Floats, |d| {
                            d.bg(active_pill_bg).font_medium()
                        })
                        .text_color(gpui_kit::rgb(if tab == LatexNavTab::Floats {
                            palette.text
                        } else {
                            palette.muted
                        }))
                        .on_click(move |_, window, cx| {
                            on_floats(LatexNavTab::Floats, window, cx)
                        })
                        .child(format!(
                            "{} ({})",
                            crate::i18n::media::LATEX_NAV_FLOATS.get(),
                            floats.len()
                        )),
                ),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("latex-nav-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .px(SPACING.inset_compact)
                        .py(SPACING.stack_tight)
                        .pr(px(14.))
                        .child(content),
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

fn render_outline_list(
    index: &ProjectIndex,
    active_file: &str,
    active_line: u32,
    cb: &NavPanelCallbacks,
) -> AnyElement {
    let palette = crate::theme::palette();
    if index.headings.is_empty() {
        return div()
            .py(SPACING.section)
            .flex()
            .justify_center()
            .text_xs()
            .text_color(gpui_kit::rgb(palette.muted))
            .child(crate::i18n::media::LATEX_NAV_NO_OUTLINE.get())
            .into_any_element();
    }

    let norm_active = active_file.replace('\\', "/");
    let active_idx = index
        .headings
        .iter()
        .enumerate()
        .rev()
        .find(|(_, h)| h.path == norm_active && h.line <= active_line)
        .map(|(i, _)| i);

    let min_level = index.headings.iter().map(|h| h.level).min().unwrap_or(2);

    let mut list = div().flex().flex_col().gap(px(2.));
    for (idx, h) in index.headings.iter().enumerate() {
        let is_active = active_idx == Some(idx);
        let depth = h.level.saturating_sub(min_level) as f32;
        let indent = depth * 12.0;
        let jump_path = h.path.clone();
        let jump_line = h.line;
        let on_jump = cb.on_jump.clone();
        let page_badge = h.pdf_page.map(|p| format!("p.{p}"));

        list = list.child(
            div()
                .id(("latex-outline-row", idx))
                .relative()
                .pl(px(8.0 + indent))
                .pr(px(6.0))
                .py(px(5.0))
                .rounded(RADIUS.chip)
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .gap(SPACING.inline_tight)
                .when(is_active, |row| {
                    row.bg(gpui_kit::rgb(palette.selection))
                })
                .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                .on_click(move |_, window, cx| on_jump(jump_path.clone(), jump_line, window, cx))
                .when(is_active, |row| {
                    row.child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .top(px(4.))
                            .bottom(px(4.))
                            .w(px(2.5))
                            .rounded(px(2.))
                            .bg(gpui_kit::rgb(palette.accent)),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.))
                        .truncate()
                        .when(h.level <= 2 || is_active, |t| t.font_medium())
                        .text_color(gpui_kit::rgb(if is_active {
                            palette.text
                        } else if h.level <= 2 {
                            palette.text
                        } else {
                            palette.muted
                        }))
                        .child(h.title.clone()),
                )
                .when_some(page_badge, |row, page| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.5))
                            .text_color(gpui_kit::rgb(palette.muted))
                            .child(page),
                    )
                }),
        );
    }
    list.into_any_element()
}

fn render_floats_list(
    floats: &[&folio_latex_core::index::LabelEntry],
    cb: &NavPanelCallbacks,
) -> AnyElement {
    let palette = crate::theme::palette();
    if floats.is_empty() {
        return div()
            .py(SPACING.section)
            .flex()
            .justify_center()
            .text_xs()
            .text_color(gpui_kit::rgb(palette.muted))
            .child(crate::i18n::media::LATEX_NAV_NO_FLOATS.get())
            .into_any_element();
    }

    let mut list = div().flex().flex_col().gap(SPACING.inline_tight);
    for (idx, item) in floats.iter().enumerate() {
        let kind_short = match item.kind {
            LabelKind::Figure => "Fig",
            LabelKind::Table => "Tab",
            LabelKind::Algorithm => "Alg",
            _ => "Ref",
        };
        let badge = match &item.compiled_number {
            Some(n) => format!("{kind_short} {n}"),
            None => kind_short.to_string(),
        };
        let jump_path = item.path.clone();
        let jump_line = item.line;
        let on_jump = cb.on_jump.clone();
        let insert_label = item.label.clone();
        let on_insert = cb.on_insert_ref.clone();

        list = list.child(
            div()
                .id(("latex-float-row", idx))
                .p(SPACING.inline)
                .rounded(RADIUS.chip)
                .bg(gpui_kit::rgb(palette.background))
                .border_1()
                .border_color(palette.subtle_border())
                .cursor_pointer()
                .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                .on_click(move |_, window, cx| on_jump(jump_path.clone(), jump_line, window, cx))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline_tight)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .min_w_0()
                                .child(
                                    div()
                                        .px(px(5.))
                                        .py(px(1.))
                                        .rounded(RADIUS.chip)
                                        .text_size(px(10.5))
                                        .font_semibold()
                                        .text_color(gpui_kit::rgb(palette.accent))
                                        .bg(palette.accent_alpha(0.14))
                                        .child(badge),
                                )
                                .child(
                                    div()
                                        .font_family("Consolas")
                                        .text_size(px(11.))
                                        .text_color(gpui_kit::rgb(palette.muted))
                                        .truncate()
                                        .child(item.label.clone()),
                                ),
                        )
                        .child(
                            div()
                                .id(("latex-float-insert-ref", idx))
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(RADIUS.chip)
                                .text_size(px(10.5))
                                .font_family("Consolas")
                                .text_color(gpui_kit::rgb(palette.text))
                                .bg(gpui_kit::rgb(palette.surface))
                                .border_1()
                                .border_color(palette.subtle_border())
                                .hover(move |s| s.bg(gpui_kit::rgb(palette.selection)))
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_insert(insert_label.clone(), window, cx);
                                })
                                .child("\\ref"),
                        ),
                )
                .when(item.title != item.label, |card| {
                    card.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(gpui_kit::rgb(palette.text))
                            .truncate()
                            .child(item.title.clone()),
                    )
                }),
        );
    }
    list.into_any_element()
}
