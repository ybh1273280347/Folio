//! Unified left navigation drawer for LaTeX documents (Collapsible Outline Tree + Floats),
//! aligned with `folio-pdf-viewer/src/sidebar.rs` motion, `SharedSelectionIndicator` slider,
//! drag resize handle, and Folio's paper-chrome surface language.

use super::LatexNavTab;
use crate::ui::{
    FolioTooltipExt as _, RADIUS, SPACING, SharedSelectionIndicator, with_folio_tooltip,
};
use folio_latex_core::index::{Heading, LabelKind, ProjectIndex};
use gpui_kit::{assets::IconName, base::StyledExt, prelude::FluentBuilder, *};
use std::collections::BTreeSet;
use std::rc::Rc;

pub(crate) const NAV_PANEL_DEFAULT_WIDTH: f32 = 244.0;
pub(crate) const NAV_PANEL_MIN_WIDTH: f32 = 180.0;
pub(crate) const NAV_PANEL_MAX_WIDTH: f32 = 380.0;

#[derive(Clone)]
pub(crate) struct LatexNavResizeDrag;

impl Render for LatexNavResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub(crate) struct NavPanelCallbacks {
    pub(crate) on_select_tab: Rc<dyn Fn(LatexNavTab, &mut Window, &mut App)>,
    pub(crate) on_toggle_fold: Rc<dyn Fn(usize, &mut Window, &mut App)>,
    pub(crate) on_jump: Rc<dyn Fn(String, u32, &mut Window, &mut App)>,
    pub(crate) on_insert_ref: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub(crate) on_start_drag: Rc<dyn Fn(f32, &mut Window, &mut App)>,
}

pub(crate) struct NavDrawerParams<'a> {
    pub(crate) open: bool,
    pub(crate) width: f32,
    pub(crate) index: &'a ProjectIndex,
    pub(crate) active_file: &'a str,
    pub(crate) active_line: u32,
    pub(crate) tab: LatexNavTab,
    pub(crate) tab_selection: SharedSelectionIndicator<LatexNavTab>,
    pub(crate) collapsed: &'a BTreeSet<usize>,
}

struct OutlineNode<'a> {
    index: usize,
    heading: &'a Heading,
    children: Vec<OutlineNode<'a>>,
}

impl OutlineNode<'_> {
    fn contains_index(&self, target: usize) -> bool {
        self.index == target || self.children.iter().any(|c| c.contains_index(target))
    }
}

fn build_outline_tree<'a>(headings: &'a [Heading]) -> Vec<OutlineNode<'a>> {
    let mut roots: Vec<OutlineNode<'a>> = Vec::new();
    let mut stack: Vec<(u8, OutlineNode<'a>)> = Vec::new();

    for (idx, h) in headings.iter().enumerate() {
        let node = OutlineNode {
            index: idx,
            heading: h,
            children: Vec::new(),
        };
        while stack.last().is_some_and(|(lvl, _)| *lvl >= h.level) {
            let (_, popped) = stack.pop().unwrap();
            if let Some((_, parent)) = stack.last_mut() {
                parent.children.push(popped);
            } else {
                roots.push(popped);
            }
        }
        stack.push((h.level, node));
    }
    while let Some((_, popped)) = stack.pop() {
        if let Some((_, parent)) = stack.last_mut() {
            parent.children.push(popped);
        } else {
            roots.push(popped);
        }
    }
    roots
}

/// Check whether the animated LaTeX navigation drawer needs rendering this frame.
pub(crate) fn drawer_progress(open: bool, window: &mut Window, cx: &mut App) -> f32 {
    crate::ui::sample_drawer("latex-nav-drawer-motion", open, window, cx)
}

/// Render the animated left-side LaTeX navigation drawer + optional right-edge resize handle.
/// Returns `(drawer_element, resize_handle_element)`.
pub(crate) fn render_drawer(
    params: NavDrawerParams<'_>,
    cb: NavPanelCallbacks,
    progress: f32,
    window: &mut Window,
    cx: &mut App,
) -> (Option<AnyElement>, Option<AnyElement>) {
    let rendered = params.open || progress > 0.001;
    if !rendered {
        return (None, None);
    }

    let palette = crate::theme::palette();
    let panel_w = params.width.clamp(NAV_PANEL_MIN_WIDTH, NAV_PANEL_MAX_WIDTH);
    let scroll = window
        .use_keyed_state("latex-nav-scroll", cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone();

    let floats: Vec<_> = params
        .index
        .labels
        .iter()
        .filter(|l| {
            matches!(
                l.kind,
                LabelKind::Figure | LabelKind::Table | LabelKind::Algorithm
            )
        })
        .collect();

    let tab_selection = params.tab_selection.clone();
    let indicator_layer = tab_selection
        .layer(params.tab, gpui_kit::Hsla::from(gpui_kit::rgb(palette.accent)))
        .radius(px(1.5))
        .map_bounds(|raw, row| {
            let bar_w = (f32::from(raw.size.width) * 0.46).clamp(24.0, 44.0);
            let bar_h = 2.5_f32;
            let local_x =
                f32::from(raw.origin.x) + (f32::from(raw.size.width) - bar_w) * 0.5;
            let local_y = (f32::from(row.size.height) - bar_h).max(0.0);
            Bounds::new(point(px(local_x), px(local_y)), size(px(bar_w), px(bar_h)))
        });

    let make_tab = |id: &'static str,
                    icon: IconName,
                    label: String,
                    mode: LatexNavTab,
                    tip: &'static str| {
        let active = params.tab == mode;
        let sel = tab_selection.clone();
        let on_select = cb.on_select_tab.clone();
        div()
            .id(id)
            .relative()
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .cursor_pointer()
            .text_size(px(12.0))
            .when(active, |t| t.font_medium().child(sel.marker()))
            .text_color(gpui_kit::rgb(if active {
                palette.accent
            } else {
                palette.muted
            }))
            .hover(move |s| {
                s.text_color(gpui_kit::rgb(if active {
                    palette.accent
                } else {
                    palette.text
                }))
            })
            .child(crate::ui::icon(icon).size(px(14.0)))
            .child(label)
            .folio_tooltip("latex-nav-sidebar", tip)
            .on_click(move |_, window, cx| on_select(mode, window, cx))
    };

    let header = div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(36.0))
                .px(px(14.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_semibold()
                        .text_color(gpui_kit::rgb(palette.text))
                        .child(crate::i18n::media::LATEX_NAV_TITLE.get()),
                ),
        )
        .child(
            div()
                .relative()
                .h(px(34.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(gpui_kit::rgb(palette.divider))
                .child(make_tab(
                    "latex-nav-tab-outline",
                    IconName::ListTree,
                    format!(
                        "{} ({})",
                        crate::i18n::media::LATEX_NAV_OUTLINE.get(),
                        params.index.headings.len()
                    ),
                    LatexNavTab::Outline,
                    crate::i18n::media::LATEX_NAV_OUTLINE.get(),
                ))
                .child(make_tab(
                    "latex-nav-tab-floats",
                    IconName::LayoutGrid,
                    format!(
                        "{} ({})",
                        crate::i18n::media::LATEX_NAV_FLOATS.get(),
                        floats.len()
                    ),
                    LatexNavTab::Floats,
                    crate::i18n::media::LATEX_NAV_FLOATS.get(),
                ))
                .child(indicator_layer),
        );

    let body: AnyElement = match params.tab {
        LatexNavTab::Outline => render_outline_tree(
            params.index,
            params.active_file,
            params.active_line,
            params.collapsed,
            &cb,
            window,
            cx,
        ),
        LatexNavTab::Floats => render_floats_list(&floats, &cb),
    };

    let inner_panel = div()
        .id("latex-nav-panel")
        .relative()
        .flex_shrink_0()
        .w(px(panel_w))
        .h_full()
        .flex()
        .flex_col()
        .bg(gpui_kit::rgb(palette.surface))
        .border_r_1()
        .border_color(gpui_kit::rgb(palette.divider))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .child(header)
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(
                    div()
                        .id("latex-nav-scroll")
                        .size_full()
                        .min_w_0()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .px(px(8.0))
                        .py(px(6.0))
                        .pr(px(14.0))
                        .child(body),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(crate::ui::scrollbar_vertical(&scroll)),
                ),
        );

    // Exact PDF sidebar slide + fade easing curve (`folio-pdf-viewer/src/sidebar.rs`).
    let eased = crate::ui::motion::resize_curve(progress);
    let drawer = div()
        .relative()
        .w(px(panel_w * eased))
        .h_full()
        .flex_shrink_0()
        .overflow_hidden()
        .child(
            div()
                .relative()
                .w(px(panel_w))
                .h_full()
                .left(px(-panel_w * (1.0 - eased)))
                .opacity(0.6 + 0.4 * eased)
                .child(inner_panel),
        )
        .when(!params.open, |d| {
            d.child(div().absolute().inset_0().block_mouse_except_scroll())
        })
        .into_any_element();

    let on_start_drag = cb.on_start_drag.clone();
    let resize_handle = (params.open && progress >= 0.999).then(|| {
        div()
            .id("latex-nav-resize")
            .w(px(5.0))
            .ml(px(-3.0))
            .flex_shrink_0()
            .h_full()
            .cursor_col_resize()
            .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
            .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                on_start_drag(f32::from(ev.position.x), window, cx);
            })
            .on_drag(LatexNavResizeDrag, |_, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| LatexNavResizeDrag)
            })
            .into_any_element()
    });

    (Some(drawer), resize_handle)
}

fn render_outline_tree(
    index: &ProjectIndex,
    active_file: &str,
    active_line: u32,
    collapsed: &BTreeSet<usize>,
    cb: &NavPanelCallbacks,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let palette = crate::theme::palette();
    if index.headings.is_empty() {
        return div()
            .py(SPACING.section)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .text_color(gpui_kit::rgb(palette.muted))
            .child(crate::ui::icon(IconName::ListTree).size(px(20.0)).opacity(0.45))
            .child(
                div()
                    .text_xs()
                    .child(crate::i18n::media::LATEX_NAV_NO_OUTLINE.get()),
            )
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

    let tree = build_outline_tree(&index.headings);
    let nodes = render_outline_nodes(&tree, 0, active_idx, collapsed, cb, window, cx);
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(1.0))
        .children(nodes)
        .into_any_element()
}

fn render_outline_nodes(
    nodes: &[OutlineNode<'_>],
    depth: usize,
    active_index: Option<usize>,
    collapsed_set: &BTreeSet<usize>,
    cb: &NavPanelCallbacks,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let palette = crate::theme::palette();
    let mut out = Vec::new();
    for node in nodes {
        let has_children = !node.children.is_empty();
        let is_collapsed = has_children && collapsed_set.contains(&node.index);
        let fold_sample = has_children.then(|| {
            crate::ui::sample_disclosure(
                ("latex-outline-node-fold", node.index),
                !is_collapsed,
                window,
                cx,
            )
        });
        let is_active = active_index == Some(node.index)
            || (is_collapsed && active_index.is_some_and(|t| node.contains_index(t)));
        let idx = node.index;
        let jump_path = node.heading.path.clone();
        let jump_line = node.heading.line;
        let on_jump = cb.on_jump.clone();
        let on_fold = cb.on_toggle_fold.clone();
        let page_badge = node.heading.pdf_page.map(crate::i18n::media::latex_page_short);

        // Smooth rotating chevron matching Markdown's outline (`src/markdown/pane/outline.rs`).
        let chevron: AnyElement = if let Some(sample) = fold_sample {
            let chev = crate::ui::fold_chevron(
                sample.open,
                px(10.0),
                gpui_kit::Hsla::from(gpui_kit::rgb(palette.muted)),
            );
            div()
                .id(("latex-outline-fold", idx))
                .w(px(14.0))
                .h(px(18.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .text_color(gpui_kit::rgb(palette.muted))
                .hover(move |h| h.text_color(gpui_kit::rgb(palette.text)))
                .cursor_pointer()
                .child(chev)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_fold(idx, window, cx);
                })
                .into_any_element()
        } else {
            div().w(px(14.0)).flex_shrink_0().into_any_element()
        };

        let full_title: SharedString = node.heading.title.clone().into();
        let title_truncated = crate::ui::TruncationProbe::new();
        let row = div()
            .id(("latex-outline-row", idx))
            .relative()
            .w_full()
            .min_w_0()
            .px(px(6.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .when(is_active, |r| r.bg(gpui_kit::rgb(palette.hover)))
            .cursor_pointer()
            .hover(move |h| h.bg(gpui_kit::rgb(palette.hover)))
            .on_click(move |_, window, cx| on_jump(jump_path.clone(), jump_line, window, cx))
            .flex()
            .flex_row()
            .items_start()
            .gap(px(4.0))
            .folio_tooltip_when("latex-outline", full_title.clone(), title_truncated.clone())
            .when(is_active, |r| {
                r.child(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(5.0))
                        .bottom(px(5.0))
                        .w(px(2.5))
                        .rounded(px(1.5))
                        .bg(gpui_kit::rgb(palette.accent)),
                )
            })
            .child(chevron)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_size(px(12.5))
                    .line_height(px(17.5))
                    .when(is_active, |t| t.font_medium())
                    .text_color(gpui_kit::rgb(if is_active {
                        palette.text
                    } else if depth == 0 {
                        palette.text
                    } else {
                        palette.muted
                    }))
                    .child(full_title.clone())
                    .child(crate::ui::measure_text_truncation(
                        full_title,
                        title_truncated,
                    )),
            )
            .when_some(page_badge, |r, page| {
                r.child(
                    div()
                        .flex_shrink_0()
                        .pt(px(1.5))
                        .text_size(px(10.5))
                        .text_color(gpui_kit::rgb(palette.muted))
                        .child(page),
                )
            });

        let mut group = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .child(row);
        // Smooth height + opacity disclosure matching Markdown's outline tree.
        if let Some(sample) = fold_sample
            && (!is_collapsed || sample.open > 0.001)
        {
            let (ml, pl) = if depth < 3 { (12.0, 4.0) } else { (10.0, 2.0) };
            let children = render_outline_nodes(
                &node.children,
                depth + 1,
                active_index,
                collapsed_set,
                cb,
                window,
                cx,
            );
            let child_group = div()
                .ml(px(ml))
                .pl(px(pl))
                .min_w_0()
                .border_l_1()
                .border_color(gpui_kit::rgb(palette.divider))
                .flex()
                .flex_col()
                .gap(px(1.0))
                .children(children);
            group = group.child(crate::ui::disclosure_body(
                ("latex-outline-body", idx),
                !is_collapsed,
                sample,
                child_group,
                window,
                cx,
            ));
        }
        out.push(group.into_any_element());
    }
    out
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
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .text_color(gpui_kit::rgb(palette.muted))
            .child(
                crate::ui::icon(IconName::LayoutGrid)
                    .size(px(20.0))
                    .opacity(0.45),
            )
            .child(
                div()
                    .text_xs()
                    .child(crate::i18n::media::LATEX_NAV_NO_FLOATS.get()),
            )
            .into_any_element();
    }

    let mut list = div().w_full().flex().flex_col().gap(px(2.0));
    for (idx, item) in floats.iter().enumerate() {
        let kind_short = match item.kind {
            LabelKind::Figure => crate::i18n::media::LATEX_FLOAT_FIG.get(),
            LabelKind::Table => crate::i18n::media::LATEX_FLOAT_TAB.get(),
            LabelKind::Algorithm => crate::i18n::media::LATEX_FLOAT_ALG.get(),
            _ => crate::i18n::media::LATEX_FLOAT_REF.get(),
        };
        let badge = match &item.compiled_number {
            Some(n) => format!("{kind_short} {n}"),
            None => kind_short.to_string(),
        };
        let page_str = item
            .compiled_page
            .as_deref()
            .and_then(|s| s.parse::<u32>().ok())
            .map(crate::i18n::media::latex_page_short);

        let jump_path = item.path.clone();
        let jump_line = item.line;
        let on_jump = cb.on_jump.clone();
        let ref_label = item.label.clone();
        let on_insert = cb.on_insert_ref.clone();

        let group_name: SharedString = format!("latex-float-row-{idx}").into();

        list = list.child(
            div()
                .id(("latex-float-item", idx))
                .group(group_name.clone())
                .w_full()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                .on_click(move |_, window, cx| on_jump(jump_path.clone(), jump_line, window, cx))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .min_w_0()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(RADIUS.chip)
                                        .bg(palette.accent_alpha(0.12))
                                        .text_size(px(10.5))
                                        .font_medium()
                                        .text_color(gpui_kit::rgb(palette.accent))
                                        .child(badge),
                                )
                                .when_some(page_str, |row, page| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(10.5))
                                            .text_color(gpui_kit::rgb(palette.muted))
                                            .child(page),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .opacity(0.0)
                                .group_hover(group_name, |s| s.opacity(1.0))
                                .child(with_folio_tooltip(
                                    ("latex-float-ref-tip", idx),
                                    "latex-nav-sidebar",
                                    crate::i18n::media::LATEX_FLOAT_INSERT_REF.get(),
                                    div()
                                        .id(("latex-float-insert-ref", idx))
                                        .w(px(22.0))
                                        .h(px(22.0))
                                        .rounded(RADIUS.chip)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(gpui_kit::rgb(palette.muted))
                                        .hover(move |s| {
                                            s.bg(palette.accent_alpha(0.14))
                                                .text_color(gpui_kit::rgb(palette.accent))
                                        })
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            on_insert(ref_label.clone(), window, cx);
                                        })
                                        .child(crate::ui::icon(IconName::Plus).size(px(12.5))),
                                )),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .line_height(px(16.5))
                        .text_color(gpui_kit::rgb(palette.text))
                        .truncate()
                        .child(item.title.clone()),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(10.5))
                        .text_color(gpui_kit::rgb(palette.muted))
                        .truncate()
                        .child(format!("\\label{{{}}}", item.label)),
                ),
        );
    }
    list.into_any_element()
}
