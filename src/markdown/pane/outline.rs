//! Shared Markdown outline panel: heading sanitization, collapsible tree,
//! active-section tracking, and smooth left-side docked / narrow-overlay layout.
use super::{MarkdownPane, OutlineHeading};
use crate::ui::{FolioTooltipExt as _, RADIUS, SPACING};
use gpui_kit::{
    assets::IconName, base::StyledExt, prelude::FluentBuilder, *,
};
use std::collections::BTreeSet;
use std::time::Duration;

pub(super) const PANEL_WIDTH: f32 = 240.0;
pub(super) const MIN_WIDTH: f32 = 180.0;
pub(super) const MAX_WIDTH: f32 = 480.0;
pub(super) const AUTO_OPEN_WIDTH: f32 = 1080.0;
pub(super) const OVERLAY_WIDTH: f32 = 940.0;
pub(super) const ANIMATION_MS: u64 = 200;
pub(super) const PEEK_OPEN_DELAY_MS: u64 = folio_ui::PEEK_OPEN_DELAY_MS;
pub(super) const PEEK_CLOSE_DELAY_MS: u64 = folio_ui::PEEK_LEAVE_GRACE_MS;
const ROW_PX: f32 = 6.0;
const CHEVRON_SLOT_W: f32 = 14.0;
const ROW_GAP: f32 = 4.0;

/// Horizontal `(ml, pl)` around the `1px` vertical guide line for a child group.
/// Keeps the guide line aligned under the parent's chevron slot with uniform
/// horizontal spacing across every tree depth.
fn child_guide_insets(_depth: usize) -> (f32, f32) {
    (12.0, 1.0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OutlineNode {
    pub(super) index: usize,
    pub(super) level: u8,
    pub(super) title: SharedString,
    pub(super) children: Vec<OutlineNode>,
}

impl OutlineNode {
    fn contains_index(&self, target: usize) -> bool {
        self.index == target
            || self
                .children
                .iter()
                .any(|child| child.contains_index(target))
    }
}

/// Build a nested heading tree from flat document headings using a level stack.
pub(super) fn build_tree(headings: &[OutlineHeading]) -> Vec<OutlineNode> {
    let mut roots: Vec<OutlineNode> = Vec::new();
    let mut stack: Vec<OutlineNode> = Vec::new();

    for (index, heading) in headings.iter().enumerate() {
        let node = OutlineNode {
            index,
            level: heading.level,
            title: heading.display_title.as_str().into(),
            children: Vec::new(),
        };
        while let Some(top) = stack.last() {
            if top.level < node.level {
                break;
            }
            let finished = stack.pop().expect("checked non-empty");
            if let Some(parent) = stack.last_mut() {
                parent.children.push(finished);
            } else {
                roots.push(finished);
            }
        }
        stack.push(node);
    }

    while let Some(finished) = stack.pop() {
        if let Some(parent) = stack.last_mut() {
            parent.children.push(finished);
        } else {
            roots.push(finished);
        }
    }

    roots
}

/// Collect indices of all headings that have at least one child heading.
pub(super) fn parent_indices(nodes: &[OutlineNode]) -> BTreeSet<usize> {
    fn walk(nodes: &[OutlineNode], out: &mut BTreeSet<usize>) {
        for node in nodes {
            if !node.children.is_empty() {
                out.insert(node.index);
                walk(&node.children, out);
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(nodes, &mut out);
    out
}

/// Strip LaTeX math delimiters/commands, Markdown syntax, and inline HTML tags
/// from heading text while preserving numbering (e.g. `一、`, `5.1`, `1.`).
pub(super) fn clean_outline_title(raw: &str) -> String {
    let step1 = strip_markdown_links(raw);
    let step2 = strip_inline_html(&step1);
    let step3 = strip_math_and_latex(&step2);
    let step4 = strip_markdown_marks(&step3);
    let collapsed = collapse_whitespace(&step4);
    if collapsed.is_empty() {
        collapse_whitespace(raw)
    } else {
        collapsed
    }
}

fn strip_markdown_links(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let is_image = bytes[i] == b'!' && i + 1 < bytes.len() && bytes[i + 1] == b'[';
        if bytes[i] == b'[' || is_image {
            let label_start = if is_image { i + 2 } else { i + 1 };
            if let Some(close_bracket) = find_matching_bracket(input, label_start)
                && close_bracket + 1 < bytes.len()
                && bytes[close_bracket + 1] == b'('
                && let Some(close_paren) = find_matching_paren(input, close_bracket + 2)
            {
                let label = &input[label_start..close_bracket];
                out.push_str(&strip_markdown_links(label));
                i = close_paren + 1;
                continue;
            }
        }
        let ch = input[i..].chars().next().expect("valid utf-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn find_matching_bracket(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 1usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => i += 2,
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn find_matching_paren(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 1usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => i += 2,
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn strip_inline_html(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(next) = bytes.get(i + 1).copied()
            && (next == b'/' || next.is_ascii_alphabetic())
            && let Some(rel_end) = input[i + 1..].find('>')
        {
            let tag_inner = &input[i + 1..i + 1 + rel_end];
            // Only strip plausible HTML tags so math like `a < b > c` stays intact.
            let name = tag_inner
                .trim_start_matches('/')
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("");
            if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric()) {
                i = i + 1 + rel_end + 1;
                continue;
            }
        }
        let ch = input[i..].chars().next().expect("valid utf-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_math_and_latex(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut in_math = false;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            match next {
                b'$' | b'{' | b'}' | b'_' | b'%' | b'#' | b'&' => {
                    out.push(next as char);
                    i += 2;
                    continue;
                }
                b',' | b';' | b':' | b' ' => {
                    out.push(' ');
                    i += 2;
                    continue;
                }
                b'!' => {
                    i += 2;
                    continue;
                }
                b if b.is_ascii_alphabetic() => {
                    let cmd_start = i + 1;
                    let mut cmd_end = cmd_start;
                    while cmd_end < bytes.len() && bytes[cmd_end].is_ascii_alphabetic() {
                        cmd_end += 1;
                    }
                    let cmd = &input[cmd_start..cmd_end];
                    if let Some(replacement) = latex_symbol(cmd) {
                        out.push_str(replacement);
                        i = cmd_end;
                        continue;
                    }
                    if is_latex_text_wrapper(cmd)
                        && cmd_end < bytes.len()
                        && bytes[cmd_end] == b'{'
                        && let Some(close) = find_matching_brace(input, cmd_end + 1)
                    {
                        let inner = &input[cmd_end + 1..close];
                        out.push_str(&strip_math_and_latex(inner));
                        i = close + 1;
                        continue;
                    }
                    if cmd == "frac"
                        && cmd_end < bytes.len()
                        && bytes[cmd_end] == b'{'
                        && let Some(c1) = find_matching_brace(input, cmd_end + 1)
                        && c1 + 1 < bytes.len()
                        && bytes[c1 + 1] == b'{'
                        && let Some(c2) = find_matching_brace(input, c1 + 2)
                    {
                        let num = strip_math_and_latex(&input[cmd_end + 1..c1]);
                        let den = strip_math_and_latex(&input[c1 + 2..c2]);
                        out.push_str(&num);
                        out.push('/');
                        out.push_str(&den);
                        i = c2 + 1;
                        continue;
                    }
                    if matches!(cmd, "left" | "right" | "big" | "Big" | "bigg" | "Bigg") {
                        i = cmd_end;
                        continue;
                    }
                    // Preserve unknown backslash sequences outside math, drop backslash inside math.
                    if !in_math {
                        out.push('\\');
                    }
                    out.push_str(cmd);
                    i = cmd_end;
                    continue;
                }
                _ => {}
            }
        }
        if bytes[i] == b'$' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'$' {
                i += 2;
            } else {
                i += 1;
            }
            in_math = !in_math;
            continue;
        }
        if in_math && (bytes[i] == b'{' || bytes[i] == b'}') {
            i += 1;
            continue;
        }
        let ch = input[i..].chars().next().expect("valid utf-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn find_matching_brace(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 1usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => i += 2,
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn is_latex_text_wrapper(cmd: &str) -> bool {
    matches!(
        cmd,
        "text"
            | "textrm"
            | "textbf"
            | "textit"
            | "texttt"
            | "mathrm"
            | "mathbf"
            | "mathit"
            | "mathsf"
            | "mathtt"
            | "mathcal"
            | "mathbb"
            | "boldsymbol"
            | "operatorname"
            | "bm"
    )
}

fn latex_symbol(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "times" => "×",
        "cdot" => "·",
        "pm" => "±",
        "div" => "÷",
        "le" | "leq" => "≤",
        "ge" | "geq" => "≥",
        "ne" | "neq" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "to" | "rightarrow" => "→",
        "leftarrow" => "←",
        "Rightarrow" => "⇒",
        "Leftrightarrow" => "⇔",
        "infty" => "∞",
        "in" => "∈",
        "notin" => "∉",
        "subset" => "⊂",
        "subseteq" => "⊆",
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" | "varepsilon" => "ε",
        "theta" => "θ",
        "lambda" => "λ",
        "mu" => "μ",
        "pi" => "π",
        "sigma" => "σ",
        "omega" => "ω",
        "Delta" => "Δ",
        "Sigma" => "Σ",
        "Omega" => "Ω",
        "quad" | "qquad" => " ",
        "dots" | "ldots" | "cdots" => "…",
        _ => return None,
    })
}

fn strip_markdown_marks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 1 < bytes.len()
            && matches!(bytes[i + 1], b'*' | b'_' | b'`' | b'~' | b'[' | b']')
        {
            out.push(bytes[i + 1] as char);
            i += 2;
            continue;
        }
        if bytes[i] == b'`' {
            i += 1;
            continue;
        }
        if i + 1 < bytes.len()
            && ((bytes[i] == b'*' && bytes[i + 1] == b'*')
                || (bytes[i] == b'_' && bytes[i + 1] == b'_')
                || (bytes[i] == b'~' && bytes[i + 1] == b'~'))
        {
            i += 2;
            continue;
        }
        let ch = input[i..].chars().next().expect("valid utf-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn collapse_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = true;
    for ch in input.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

#[derive(Clone, Copy)]
struct OutlineColors {
    panel_bg: Rgba,
    panel_border: Rgba,
    header_text: Rgba,
    header_hover_text: Rgba,
    item_text_root: Rgba,
    item_text_nested: Rgba,
    item_text_hover: Rgba,
    item_text_active: Rgba,
    item_bg_active: Rgba,
    item_bg_hover: Rgba,
    item_bg_pressed: Rgba,
    accent_bar: Rgba,
    chevron: Rgba,
    chevron_hover: Rgba,
    guide_line: Rgba,
}

impl OutlineColors {
    fn current() -> Self {
        let palette = crate::theme::palette();
        let dark = palette.is_dark();
        let text = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover = gpui_kit::rgb(palette.hover);
        let pressed = gpui_kit::rgb(palette.pressed);
        let divider = gpui_kit::rgb(palette.divider);
        Self {
            panel_bg: palette.elevated_surface(),
            panel_border: divider,
            header_text: muted.opacity(0.85),
            header_hover_text: text,
            item_text_root: text.opacity(if dark { 0.80 } else { 0.78 }),
            item_text_nested: muted,
            item_text_hover: text,
            item_text_active: text,
            item_bg_active: hover.opacity(if dark { 0.88 } else { 0.76 }),
            item_bg_hover: hover.opacity(if dark { 0.60 } else { 0.65 }),
            item_bg_pressed: pressed,
            accent_bar: gpui_kit::rgb(palette.accent),
            chevron: muted.opacity(0.58),
            chevron_hover: text,
            guide_line: divider,
        }
    }
}

fn render_panel_body(
    pane: &MarkdownPane,
    overlay: bool,
    window: &mut Window,
    cx: &mut Context<MarkdownPane>,
) -> Stateful<Div> {
    let mut colors = OutlineColors::current();
    if pane.backdrop_visible {
        // Docked outline shares the document backdrop transparently; only the narrow-screen
        // overlay drawer keeps an opaque-ish surface so it stays legible over document text.
        colors.panel_bg = colors.panel_bg.opacity(0.90);
        colors.item_bg_active = colors.item_bg_active.opacity(0.55);
        colors.item_bg_hover = colors.item_bg_hover.opacity(0.45);
        colors.item_bg_pressed = colors.item_bg_pressed.opacity(0.6);
        colors.guide_line = colors.guide_line.opacity(0.55);
    }
    let tree = &pane.outline_tree;
    let all_parents = &pane.outline_parents;
    let has_any_parents = !all_parents.is_empty();
    let all_collapsed = has_any_parents
        && all_parents
            .iter()
            .all(|ix| pane.outline_collapsed.contains(ix));

    let header = div()
        .flex_shrink_0()
        .pt(SPACING.stack)
        .pb(SPACING.stack_tight)
        .pl(SPACING.inset)
        .pr(SPACING.inset)
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .id("md-outline-header-toggle")
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .py(SPACING.inline_tight)
                .px(SPACING.inline_tight)
                .rounded(RADIUS.chip)
                .text_size(px(12.))
                .font_medium()
                .text_color(colors.header_text)
                .when(has_any_parents, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.text_color(colors.header_hover_text))
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            if all_collapsed {
                                pane.outline_collapsed.clear();
                            } else {
                                pane.outline_collapsed.clone_from(&pane.outline_parents);
                            }
                            cx.notify();
                        }))
                })
                .child(crate::i18n::markdown::OUTLINE_TITLE.get())
                .when(has_any_parents, |el| {
                    el.child(
                        crate::ui::icon(if all_collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .w(px(12.))
                        .h(px(12.)),
                    )
                }),
        );

    const VIRTUALIZE_THRESHOLD: usize = 64;
    let outline_scroll_y = f32::from(-pane.outline_scroll.offset().y).max(0.0);
    let outline_viewport_h = f32::from(pane.outline_scroll.bounds().size.height).max(600.0);
    let use_virtualized = pane.headings.len() > VIRTUALIZE_THRESHOLD;

    let list_content = if tree.is_empty() {
        div()
            .px(SPACING.inline)
            .py(SPACING.stack)
            .text_size(px(12.5))
            .text_color(colors.header_text)
            .child(crate::i18n::markdown::OUTLINE_EMPTY.get())
            .into_any_element()
    } else if use_virtualized {
        div()
            .w_full()
            .min_w_0()
            .ml(SPACING.inline_tight)
            .pl(px(1.))
            .border_l_1()
            .border_color(colors.guide_line)
            .child(render_virtualized_nodes(
                tree,
                has_any_parents,
                pane.active_heading,
                &pane.outline_collapsed,
                outline_scroll_y,
                outline_viewport_h,
                colors,
                cx,
            ))
            .into_any_element()
    } else {
        div()
            .w_full()
            .min_w_0()
            .ml(SPACING.inline_tight)
            .pl(px(1.))
            .border_l_1()
            .border_color(colors.guide_line)
            .child(render_nodes(
                tree,
                0,
                has_any_parents,
                pane.active_heading,
                &pane.outline_collapsed,
                colors,
                window,
                cx,
            ))
            .into_any_element()
    };

    let scroll_area = div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(
            div()
                .id("markdown-outline-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&pane.outline_scroll)
                .on_scroll(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    if use_virtualized {
                        cx.notify();
                    }
                }))
                .pl(SPACING.inset_surface)
                .pr(px(16.))
                .pb(SPACING.section)
                .when(use_virtualized, |scroll_div| {
                    let scroll = pane.outline_scroll.clone();
                    let entity = cx.entity().downgrade();
                    scroll_div.child(
                        canvas(
                            move |_, window, _| {
                                let current_y = f32::from(-scroll.offset().y).max(0.0);
                                if (current_y - outline_scroll_y).abs() > 1.0 {
                                    let entity = entity.clone();
                                    window.on_next_frame(move |_, cx| {
                                        let _ = entity.update(cx, |_, cx| cx.notify());
                                    });
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .h_0()
                        .w_0()
                        .flex_shrink_0(),
                    )
                })
                .child(list_content),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .child(crate::ui::scrollbar_vertical(&pane.outline_scroll)),
        );

    div()
        .id("markdown-outline-panel")
        .w_full()
        .h_full()
        .flex_shrink_0()
        .when(overlay, |panel| {
            panel
                .bg(colors.panel_bg)
                .border_r_1()
                .border_color(colors.panel_border)
                .shadow(vec![
                    BoxShadow::new(px(6.), px(0.), hsla(0., 0., 0., 0.08)).blur_radius(px(20.)),
                    BoxShadow::new(px(1.), px(0.), hsla(0., 0., 0., 0.04)).blur_radius(px(4.)),
                ])
                .occlude()
                .on_scroll(|_, _, cx| cx.stop_propagation())
        })
        .font_family(crate::ui::sans_font(&pane.settings.interface_font))
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(header)
        .child(scroll_area)
}

struct FlatOutlineItem<'a> {
    node: &'a OutlineNode,
    depth: usize,
    has_children: bool,
    is_collapsed: bool,
}

fn collect_flat_outline<'a>(
    nodes: &'a [OutlineNode],
    depth: usize,
    collapsed: &BTreeSet<usize>,
    out: &mut Vec<FlatOutlineItem<'a>>,
) {
    for node in nodes {
        let has_children = !node.children.is_empty();
        let is_collapsed = has_children && collapsed.contains(&node.index);
        out.push(FlatOutlineItem {
            node,
            depth,
            has_children,
            is_collapsed,
        });
        if has_children && !is_collapsed {
            collect_flat_outline(&node.children, depth + 1, collapsed, out);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_virtualized_nodes(
    nodes: &[OutlineNode],
    reserve_chevron_slot: bool,
    active_heading: Option<usize>,
    collapsed: &BTreeSet<usize>,
    scroll_y: f32,
    viewport_h: f32,
    colors: OutlineColors,
    cx: &mut Context<MarkdownPane>,
) -> Div {
    let mut flat = Vec::new();
    collect_flat_outline(nodes, 0, collapsed, &mut flat);

    const GAP_PX: f32 = 4.0;
    const ROOT_ROW_H: f32 = 25.0; // 18px line_height + 2 * 3.5px py
    const NESTED_ROW_H: f32 = 22.5; // 17.5px line_height + 2 * 2.5px py
    let overscan = 8.0 * (ROOT_ROW_H + GAP_PX);
    let viewport_top = (scroll_y - overscan).max(0.0);
    let viewport_bottom = scroll_y + viewport_h + overscan;

    let mut children: Vec<AnyElement> = Vec::new();
    let mut layout_y = 0.0_f32;
    let mut skipped_height = 0.0_f32;
    let flush_spacer = |out: &mut Vec<AnyElement>, skipped: &mut f32| {
        if *skipped > 0.0 {
            out.push(div().h(px(*skipped)).flex_shrink_0().into_any_element());
            *skipped = 0.0;
        }
    };

    for item in &flat {
        let row_h = if item.depth == 0 {
            ROOT_ROW_H
        } else {
            NESTED_ROW_H
        };
        let slot_h = row_h + GAP_PX;
        let top = layout_y;
        layout_y += slot_h;
        if layout_y <= viewport_top || top >= viewport_bottom {
            skipped_height += slot_h;
            continue;
        }
        flush_spacer(&mut children, &mut skipped_height);

        let node = item.node;
        let depth = item.depth;
        let index = node.index;
        let is_direct_active = active_heading == Some(index);
        let is_collapsed_ancestor_active =
            item.is_collapsed && active_heading.is_some_and(|active_ix| node.contains_index(active_ix));
        let is_active = is_direct_active || is_collapsed_ancestor_active;

        let font_size = if depth == 0 { px(13.) } else { px(12.5) };
        let line_height = if depth == 0 { px(18.) } else { px(17.5) };
        let row_py = if depth == 0 { px(3.5) } else { px(2.5) };
        let rest_color = if is_active {
            colors.item_text_active
        } else if depth == 0 {
            colors.item_text_root
        } else {
            colors.item_text_nested
        };
        let full_title = node.title.clone();
        let (guide_ml, guide_pl) = child_guide_insets(0);
        let step_x = guide_ml + 1.0 + guide_pl;
        let indent_px = depth as f32 * step_x;

        let row = div()
            .id(("md-outline-item", index))
            .relative()
            .flex()
            .items_start()
            .gap(px(ROW_GAP))
            .w_full()
            .min_w_0()
            .px(px(ROW_PX))
            .py(row_py)
            .rounded(RADIUS.chip)
            .cursor_pointer()
            .text_size(font_size)
            .line_height(line_height)
            .text_color(rest_color)
            .when(is_active, |row| {
                row.bg(colors.item_bg_active).font_medium().child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(5.))
                        .bottom(px(5.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(colors.accent_bar),
                )
            })
            .when(!is_active, |row| {
                row.hover(move |s| {
                    s.bg(colors.item_bg_hover)
                        .text_color(colors.item_text_hover)
                })
                .active(move |s| s.bg(colors.item_bg_pressed))
            })
            .when(reserve_chevron_slot, |row| {
                if item.has_children {
                    let open = if item.is_collapsed { 0.0 } else { 1.0 };
                    row.child(
                        div()
                            .id(("md-outline-fold", index))
                            .w(px(CHEVRON_SLOT_W))
                            .h(line_height)
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(RADIUS.chip)
                            .text_color(colors.chevron)
                            .hover(move |s| s.text_color(colors.chevron_hover))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |pane, _, _, cx| {
                                cx.stop_propagation();
                                if !pane.outline_collapsed.remove(&index) {
                                    pane.outline_collapsed.insert(index);
                                }
                                cx.notify();
                            }))
                            .child(crate::ui::fold_chevron(open, px(10.), colors.chevron)),
                    )
                } else {
                    row.child(div().w(px(CHEVRON_SLOT_W)).h(line_height).flex_shrink_0())
                }
            })
            .map(|row| {
                let title_truncated = crate::ui::TruncationProbe::new();
                row.folio_tooltip_when("md-outline", full_title.clone(), title_truncated.clone())
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(node.title.clone())
                            .child(crate::ui::measure_text_truncation(
                                node.title.clone(),
                                title_truncated,
                            )),
                    )
            })
            .on_click(cx.listener(move |pane, _, window, cx| {
                pane.on_outline_heading_click(index, window, cx);
            }));

        let wrapper = div()
            .relative()
            .w_full()
            .min_w_0()
            .h(px(slot_h))
            .pb(px(GAP_PX))
            .pl(px(indent_px))
            .flex_shrink_0()
            .children((0..depth).map(|d| {
                let x = d as f32 * step_x + guide_ml;
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(x))
                    .w(px(1.))
                    .bg(colors.guide_line)
            }))
            .child(row);
        children.push(wrapper.into_any_element());
    }
    flush_spacer(&mut children, &mut skipped_height);

    div().flex().flex_col().w_full().min_w_0().children(children)
}

fn render_nodes(
    nodes: &[OutlineNode],
    depth: usize,
    reserve_chevron_slot: bool,
    active_heading: Option<usize>,
    collapsed: &BTreeSet<usize>,
    colors: OutlineColors,
    window: &mut Window,
    cx: &mut Context<MarkdownPane>,
) -> Div {
    let mut list = div()
        .flex()
        .flex_col()
        .gap(SPACING.inline_tight)
        .w_full()
        .min_w_0();

    for node in nodes {
        let index = node.index;
        let has_children = !node.children.is_empty();
        let is_collapsed = has_children && collapsed.contains(&index);
        let fold_sample = has_children.then(|| {
            crate::ui::sample_disclosure(("md-outline-node-fold", index), !is_collapsed, window, cx)
        });
        let is_direct_active = active_heading == Some(index);
        let is_collapsed_ancestor_active =
            is_collapsed && active_heading.is_some_and(|active_ix| node.contains_index(active_ix));
        let is_active = is_direct_active || is_collapsed_ancestor_active;

        let font_size = if depth == 0 { px(13.) } else { px(12.5) };
        let line_height = if depth == 0 { px(18.) } else { px(17.5) };
        let row_py = if depth == 0 { px(3.5) } else { px(2.5) };
        let rest_color = if is_active {
            colors.item_text_active
        } else if depth == 0 {
            colors.item_text_root
        } else {
            colors.item_text_nested
        };
        let full_title = node.title.clone();

        let fold_chevron =
            fold_sample.map(|sample| crate::ui::fold_chevron(sample.open, px(10.), colors.chevron));

        let row = div()
            .id(("md-outline-item", index))
            .relative()
            .flex()
            .items_start()
            .gap(px(ROW_GAP))
            .w_full()
            .min_w_0()
            .px(px(ROW_PX))
            .py(row_py)
            .rounded(RADIUS.chip)
            .cursor_pointer()
            .text_size(font_size)
            .line_height(line_height)
            .text_color(rest_color)
            .when(is_active, |row| {
                row.bg(colors.item_bg_active).font_medium().child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(5.))
                        .bottom(px(5.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(colors.accent_bar),
                )
            })
            .when(!is_active, |row| {
                row.hover(move |s| {
                    s.bg(colors.item_bg_hover)
                        .text_color(colors.item_text_hover)
                })
                .active(move |s| s.bg(colors.item_bg_pressed))
            })
            .when(reserve_chevron_slot, |row| {
                if let Some(chev) = fold_chevron {
                    row.child(
                        div()
                            .id(("md-outline-fold", index))
                            .w(px(CHEVRON_SLOT_W))
                            .h(line_height)
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(RADIUS.chip)
                            .text_color(colors.chevron)
                            .hover(move |s| s.text_color(colors.chevron_hover))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |pane, _, _, cx| {
                                cx.stop_propagation();
                                if !pane.outline_collapsed.remove(&index) {
                                    pane.outline_collapsed.insert(index);
                                }
                                cx.notify();
                            }))
                            .child(chev),
                    )
                } else {
                    row.child(div().w(px(CHEVRON_SLOT_W)).h(line_height).flex_shrink_0())
                }
            })
            .map(|row| {
                let title_truncated = crate::ui::TruncationProbe::new();
                row.folio_tooltip_when("md-outline", full_title.clone(), title_truncated.clone())
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(node.title.clone())
                            .child(crate::ui::measure_text_truncation(
                                node.title.clone(),
                                title_truncated,
                            )),
                    )
            })
            .on_click(cx.listener(move |pane, _, window, cx| {
                pane.on_outline_heading_click(index, window, cx);
            }));

        list = list.child(row);

        if let Some(sample) = fold_sample
            && (!is_collapsed || sample.open > 0.001)
        {
            let (guide_ml, guide_pl) = child_guide_insets(depth);
            let child_group = div()
                .ml(px(guide_ml))
                .pl(px(guide_pl))
                .mt(SPACING.inline_tight)
                .mb(SPACING.inline_tight)
                .border_l_1()
                .border_color(colors.guide_line)
                .child(render_nodes(
                    &node.children,
                    depth + 1,
                    reserve_chevron_slot,
                    active_heading,
                    collapsed,
                    colors,
                    window,
                    cx,
                ));
            list = list.child(crate::ui::disclosure_body(
                ("md-outline-body", index),
                !is_collapsed,
                sample,
                child_group,
                window,
                cx,
            ));
        }
    }

    list
}

/// Render the docked left-side outline with smooth 200ms ease-out width + slide animation.
pub(super) fn render_docked(
    pane: &MarkdownPane,
    window: &mut Window,
    cx: &mut Context<MarkdownPane>,
) -> AnyElement {
    let panel = render_panel_body(pane, false, window, cx);
    let width = pane.docked_outline_panel_width();

    // Initial wide-screen auto-open renders statically without sliding in on document load.
    if !pane.outline_closing && pane.outline_anim_gen == 0 {
        return div()
            .w(px(width))
            .h_full()
            .flex_shrink_0()
            .overflow_hidden()
            .child(panel)
            .into_any_element();
    }

    let closing = pane.outline_closing;
    let anim_id = ("md-outline-dock-anim", pane.outline_anim_gen);
    let inner_anim_id = ("md-outline-dock-slide", pane.outline_anim_gen);
    let duration = Duration::from_millis(ANIMATION_MS);

    let sliding_inner = div()
        .relative()
        .w(px(width))
        .h_full()
        .flex_shrink_0()
        .child(panel)
        .with_animation(
            inner_anim_id,
            Animation::new(duration).with_easing(ease_out_cubic),
            move |el, t| {
                let progress = if closing { 1.0 - t } else { t };
                el.left(px(-width * (1.0 - progress)))
            },
        );

    div()
        .h_full()
        .flex_shrink_0()
        .overflow_hidden()
        .child(sliding_inner)
        .with_animation(
            anim_id,
            Animation::new(duration).with_easing(ease_out_cubic),
            move |el, t| {
                let progress = if closing { 1.0 - t } else { t };
                el.w(px(width * progress))
            },
        )
        .into_any_element()
}

/// Render the narrow-screen left overlay drawer with backdrop click-outside dismissal.
pub(super) fn render_overlay(
    pane: &MarkdownPane,
    window: &mut Window,
    cx: &mut Context<MarkdownPane>,
) -> AnyElement {
    let closing = pane.outline_closing;
    let anim_gen = pane.outline_anim_gen;
    let duration = Duration::from_millis(ANIMATION_MS);
    let panel = render_panel_body(pane, true, window, cx);

    let scrim = if crate::theme::palette().is_dark() {
        rgba(0x07090d70)
    } else {
        rgba(0x16161622)
    };
    let backdrop = div()
        .id("md-outline-overlay-backdrop")
        .absolute()
        .inset_0()
        .bg(scrim)
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|pane, _, _, cx| {
                pane.close_outline(cx);
                cx.stop_propagation();
            }),
        )
        .with_animation(
            ("md-outline-backdrop-anim", anim_gen),
            Animation::new(duration).with_easing(ease_out_cubic),
            move |el, t| {
                let progress = if closing { 1.0 - t } else { t };
                el.opacity(progress)
            },
        );

    let width = pane.floating_outline_panel_width();
    let drawer = div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(px(width))
        .child(panel)
        .child(
            render_resize_handle("md-outline-overlay-resize", false, cx)
                .absolute()
                .top_0()
                .bottom_0()
                .right_0(),
        )
        .with_animation(
            ("md-outline-overlay-slide", anim_gen),
            Animation::new(duration).with_easing(ease_out_cubic),
            move |el, t| {
                let progress = if closing { 1.0 - t } else { t };
                el.left(px(-width * (1.0 - progress)))
            },
        );

    div()
        .id("md-outline-overlay-layer")
        .absolute()
        .inset_0()
        .overflow_hidden()
        .child(backdrop)
        .child(drawer)
        .into_any_element()
}

/// Render the floating hover-peek outline card when the docked outline is closed.
pub(super) fn render_peek(
    pane: &MarkdownPane,
    window: &mut Window,
    cx: &mut Context<MarkdownPane>,
) -> Option<AnyElement> {
    let peek_active = pane.outline_peek_open && pane.can_peek_outline();
    let sample = {
        let mut presence = pane.outline_peek_presence.borrow_mut();
        if !presence.should_render(peek_active) {
            return None;
        }
        let s = crate::ui::sample_presence(
            &mut presence,
            peek_active,
            crate::ui::motion::HOVER_PREVIEW,
            window,
        );
        if !peek_active && !s.active && s.raw <= 0.0 {
            return None;
        }
        s
    };

    let palette = crate::theme::palette();
    let mut peek_bg: Hsla = palette.elevated_surface().into();
    if palette.is_dark() {
        peek_bg.l = (peek_bg.l + 0.04).min(1.0);
        peek_bg.a = 0.91;
    } else {
        peek_bg.l = (peek_bg.l + 0.03).min(1.0);
        peek_bg.a = 0.93;
    }
    let peek_border = if palette.is_dark() {
        hsla(0., 0., 1., 0.12)
    } else {
        hsla(0., 0., 0., 0.09)
    };
    let slide = if cx.reduce_motion() {
        0.0
    } else {
        -8.0 * (1.0 - sample.geometry)
    };
    let width = pane.floating_outline_panel_width();
    let panel = render_panel_body(pane, false, window, cx);

    Some(
        div()
            .id("md-outline-peek-overlay")
            .absolute()
            .top(px(-6.))
            .bottom(SPACING.inset)
            .left(px(f32::from(SPACING.inline) + slide))
            .w(px(width))
            .pt(px(10.))
            .opacity(sample.opacity.clamp(0.0, 1.0))
            .on_hover(cx.listener(|pane, hovered, _, cx| {
                pane.on_outline_peek_bridge_hover(*hovered, cx);
            }))
            .child(
                div()
                    .id("md-outline-peek-card")
                    .relative()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .bg(peek_bg)
                    .rounded(px(crate::ui::PANEL_RADIUS))
                    .border_1()
                    .border_color(peek_border)
                    .overflow_hidden()
                    .occlude()
                    .on_hover(cx.listener(|pane, hovered, _, cx| {
                        pane.on_outline_peek_panel_hover(*hovered, cx);
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_mouse_down(MouseButton::Right, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_scroll(|_, _, cx| {
                        cx.stop_propagation();
                    })
                    .shadow(vec![
                        BoxShadow::new(
                            px(0.),
                            px(8.),
                            hsla(0., 0., 0., if palette.is_dark() { 0.30 } else { 0.09 }),
                        )
                        .blur_radius(px(20.)),
                        BoxShadow::new(
                            px(0.),
                            px(2.),
                            hsla(0., 0., 0., if palette.is_dark() { 0.16 } else { 0.04 }),
                        )
                        .blur_radius(px(6.)),
                    ])
                    .child(panel)
                    .child(
                        render_resize_handle("md-outline-peek-resize", false, cx)
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right_0(),
                    ),
            )
            .into_any_element(),
    )
}

/// Shared right-edge drag handle for resizing docked, overlay, and floating-peek outline panels.
pub(super) fn render_resize_handle(
    id: &'static str,
    source_border: bool,
    cx: &mut Context<MarkdownPane>,
) -> Stateful<Div> {
    let hover_bg = if source_border {
        crate::theme::color(0xe8e7e3)
    } else {
        gpui_kit::rgb(crate::theme::palette().hover)
    };
    div()
        .id(id)
        .w(px(5.))
        .flex_shrink_0()
        .h_full()
        .when(source_border, |el| {
            el.border_l_1()
                .border_color(gpui_kit::rgb(crate::theme::palette().divider))
        })
        .cursor_col_resize()
        .hover(move |s| s.bg(hover_bg))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|pane, ev: &MouseDownEvent, _, cx| {
                pane.outline_drag = Some((f32::from(ev.position.x), pane.outline_panel_width()));
                cx.stop_propagation();
            }),
        )
        .on_drag(super::OutlineResizeDrag, |_, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| super::OutlineResizeDrag)
        })
}

#[cfg(test)]
mod tests {
    use super::{OutlineHeading, build_tree, clean_outline_title, parent_indices};

    #[test]
    fn cleans_latex_markdown_and_keeps_numbering() {
        assert_eq!(
            clean_outline_title(r#"例子 1: $P = \text{"abaabcac"}$"#),
            r#"例子 1: P = "abaabcac""#
        );
        assert_eq!(
            clean_outline_title("一、底层逻辑：30秒讲透 $O(m+n)$"),
            "一、底层逻辑：30秒讲透 O(m+n)"
        );
        assert_eq!(
            clean_outline_title("为什么 `next[j]` 会退回"),
            "为什么 next[j] 会退回"
        );
        assert_eq!(
            clean_outline_title("5.1 **标准 KMP** 与 [真题解析](https://example.com/a(1))"),
            "5.1 标准 KMP 与 真题解析"
        );
        assert_eq!(
            clean_outline_title(r"当 $a < b$ 且 $x \le y \times 2$ 时"),
            "当 a < b 且 x ≤ y × 2 时"
        );
        assert_eq!(
            clean_outline_title("6.2 <mark>重要</mark>：__易错点__"),
            "6.2 重要：易错点"
        );
    }

    #[test]
    fn builds_nested_outline_tree_correctly() {
        let headings = vec![
            OutlineHeading {
                range: 0..1,
                line: 0,
                level: 2,
                title: "1. Intro".into(),
                display_title: "1. Intro".into(),
            },
            OutlineHeading {
                range: 2..3,
                line: 1,
                level: 2,
                title: "2. Core".into(),
                display_title: "2. Core".into(),
            },
            OutlineHeading {
                range: 4..5,
                line: 2,
                level: 3,
                title: "2.1 Sub A".into(),
                display_title: "2.1 Sub A".into(),
            },
            OutlineHeading {
                range: 6..7,
                line: 3,
                level: 4,
                title: "2.1.1 Deep".into(),
                display_title: "2.1.1 Deep".into(),
            },
            OutlineHeading {
                range: 8..9,
                line: 4,
                level: 3,
                title: "2.2 Sub B".into(),
                display_title: "2.2 Sub B".into(),
            },
            OutlineHeading {
                range: 10..11,
                line: 5,
                level: 2,
                title: "3. End".into(),
                display_title: "3. End".into(),
            },
        ];
        let tree = build_tree(&headings);
        assert_eq!(tree.len(), 3);
        assert!(tree[0].children.is_empty());
        assert_eq!(tree[1].children.len(), 2);
        assert_eq!(tree[1].children[0].children.len(), 1);
        assert_eq!(tree[1].children[0].children[0].title.as_ref(), "2.1.1 Deep");
        assert!(tree[2].children.is_empty());

        let parents = parent_indices(&tree);
        assert!(parents.contains(&1));
        assert!(parents.contains(&2));
        assert!(!parents.contains(&0));
    }

    #[test]
    fn outline_indentation_is_strictly_hierarchical_by_depth() {
        let text_x = |depth: usize, reserve_chevron: bool| -> f32 {
            let group_offset: f32 = (0..depth)
                .map(|d| {
                    let (ml, pl) = super::child_guide_insets(d);
                    ml + 1.0 + pl
                })
                .sum();
            let row_prefix = super::ROW_PX
                + if reserve_chevron {
                    super::CHEVRON_SLOT_W + super::ROW_GAP
                } else {
                    0.0
                };
            group_offset + row_prefix
        };

        // Every nested level strictly indents beyond its parent, regardless of
        // whether a sibling group has grandchildren.
        for d in 0..5 {
            assert!(
                text_x(d + 1, true) > text_x(d, true),
                "depth {} should indent beyond depth {}",
                d + 1,
                d
            );
        }
        // Guide line at depth 0 sits under the parent's chevron slot.
        let (ml0, _) = super::child_guide_insets(0);
        assert!(ml0 >= super::ROW_PX && ml0 <= super::ROW_PX + super::CHEVRON_SLOT_W);
    }
}
