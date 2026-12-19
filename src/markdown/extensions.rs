//! Content extensions shared by the editor, AI replies, and annotation placement.

use std::sync::Arc;

use crate::math::{MathDisplaySize, MathRenderer};
use crate::ui::RADIUS;
use gpui_kit::{
    base::{
        Theme,
        text::{FoldSurfaceRenderers, MarkdownExtensions},
    },
    prelude::FluentBuilder as _,
    *,
};
use markdown_editor::{callout_container, callout_header};

pub(super) const CALLOUTS: &[(&str, &str, u32)] = &[
    ("note", "ⓘ  Note", 0x0969da),
    ("info", "ⓘ  Info", 0x0969da),
    ("abstract", "≡  Abstract", 0x0969da),
    ("summary", "≡  Summary", 0x0969da),
    ("tldr", "≡  TL;DR", 0x0969da),
    ("tip", "✓  Tip", 0x1a7f37),
    ("success", "✓  Success", 0x1a7f37),
    ("check", "✓  Check", 0x1a7f37),
    ("done", "✓  Done", 0x1a7f37),
    ("important", "◉  Important", 0x8250df),
    ("warning", "⚠  Warning", 0x9a6700),
    ("question", "?  Question", 0x9a6700),
    ("help", "?  Help", 0x9a6700),
    ("faq", "?  FAQ", 0x9a6700),
    ("todo", "☐  Todo", 0x0969da),
    ("caution", "⊗  Caution", 0xcf222e),
    ("danger", "⊗  Danger", 0xcf222e),
    ("error", "⊗  Error", 0xcf222e),
    ("failure", "✕  Failure", 0xcf222e),
    ("fail", "✕  Fail", 0xcf222e),
    ("missing", "✕  Missing", 0xcf222e),
    ("bug", "✦  Bug", 0xcf222e),
    ("example", "❖  Example", 0x8250df),
    ("quote", "❝  Quote", 0x6e7781),
    ("cite", "❝  Cite", 0x6e7781),
];

fn resolve_callout_style(name: &str, cx: &App) -> (SharedString, Hsla) {
    if let Some(&(_, title, color)) = CALLOUTS.iter().find(|&&(key, _, _)| key == name) {
        return (title.into(), gpui_kit::rgb(color).into());
    }
    let mut chars = name.chars();
    let label = match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => "Note".to_string(),
    };
    (label.into(), Theme::global(cx).tokens.colors.primary)
}

fn fold_surface_renderers() -> FoldSurfaceRenderers {
    FoldSurfaceRenderers {
        callout_container: Arc::new(|name, has_title, _, cx| {
            let (title, color) = resolve_callout_style(name, cx);
            let container = callout_container(color);
            if has_title {
                container
            } else {
                container.child(callout_header(title, color).pb(px(6.)))
            }
        }),
        callout_header: Arc::new(|name, _, cx| {
            let (title, color) = resolve_callout_style(name, cx);
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(6.))
                .child(callout_header(title, color).flex_shrink_0())
        }),
        details_container: Arc::new(|has_summary, _, cx| {
            let colors = &Theme::global(cx).tokens.colors;
            let accent = colors.primary;
            let border = colors.border;
            let is_dark = colors.background.l < 0.5;
            let card_bg = colors.muted.opacity(if is_dark { 0.45 } else { 0.55 });
            let container = div()
                .relative()
                .overflow_hidden()
                .rounded(RADIUS.control)
                .border_1()
                .border_color(border)
                .bg(card_bg)
                .pl(px(16.))
                .pr(px(14.))
                .py(px(10.))
                .child(
                    div()
                        .absolute()
                        .left(px(5.))
                        .top(px(8.))
                        .bottom(px(8.))
                        .w(px(3.))
                        .rounded_full()
                        .bg(accent),
                );
            if has_summary {
                container
            } else {
                container.child(
                    div()
                        .pb(px(6.))
                        .mb(px(6.))
                        .border_b_1()
                        .border_color(colors.divider.opacity(0.55))
                        .font_weight(FontWeight::MEDIUM)
                        .child(crate::i18n::markdown::SLASH_DETAILS.get()),
                )
            }
        }),
        details_header: Arc::new(|has_body, _, cx| {
            let divider = Theme::global(cx).tokens.colors.divider;
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(6.))
                .when(has_body, |header| {
                    header
                        .pb(px(6.))
                        .border_b_1()
                        .border_color(divider.opacity(0.55))
                })
        }),
    }
}

/// Build Folio's shared Markdown extensions (math typesetting + 25 callout surfaces)
/// for `BlockEditor` / `BlockEditorModel`, which parse foldable containers natively.
pub(crate) fn markdown_extensions(
    math: &Entity<MathRenderer>,
    display_size: MathDisplaySize,
    cx: &App,
) -> MarkdownExtensions {
    let mut extensions = MarkdownExtensions::default()
        .plugin(math.read(cx).plugin(false, math.clone(), display_size))
        .plugin(math.read(cx).plugin(true, math.clone(), display_size));
    for &(name, title, color) in CALLOUTS {
        let hsla: Hsla = gpui_kit::rgb(color).into();
        extensions = extensions.block_surface(name, move |_, _| {
            callout_container(hsla).child(callout_header(title.into(), hsla).pb(px(6.)))
        });
    }
    extensions
}

/// Build Folio's Markdown extensions for read-only `TextView::markdown` previews
/// (hover cards, Canvas excerpts, AI replies, annotation comments), expanding
/// foldable callouts (`[!name]-`/`+`, titled callouts) and `<details>` containers.
pub(crate) fn preview_markdown_extensions(
    math: &Entity<MathRenderer>,
    display_size: MathDisplaySize,
    cx: &App,
) -> MarkdownExtensions {
    markdown_extensions(math, display_size, cx).fold_surfaces(fold_surface_renderers())
}
