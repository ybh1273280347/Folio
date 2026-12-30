//! Shared annotation card UI and Markdown comment renderer for PDF and Markdown panes.

use super::HIGHLIGHT_COLORS;
use crate::theme::Palette;
use crate::ui::{RADIUS, SPACING};
use gpui_kit::{
    base::{
        input::{Textarea, TextareaState},
        text::{MarkdownExtensions, TextView, TextViewStyle},
    },
    prelude::FluentBuilder,
    *,
};

/// Resolve the display RGB color for a highlight color name, falling back to the theme accent.
pub fn highlight_dot_color(color_name: &str, palette: Palette) -> Hsla {
    HIGHLIGHT_COLORS
        .iter()
        .find(|(name, _, _)| *name == color_name)
        .map(|(_, _, hex)| gpui_kit::rgb(*hex).into())
        .unwrap_or_else(|| gpui_kit::rgb(palette.accent).into())
}

/// Body size of rendered annotation comments; heading levels scale from it.
const ANNOTATION_BODY_SIZE: f32 = 12.5;

/// Compact `TextViewStyle` tailored for rendered Markdown inside narrow annotation cards and popovers.
pub fn annotation_markdown_style(cx: &App) -> TextViewStyle {
    let palette = crate::theme::palette();
    let base = TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx));
    let base = markdown_editor::markdown_table_style(base);
    let soft_selection = base.selection().alpha(0.3);
    let code_bg = gpui_kit::rgb(palette.code_background);
    crate::ui::apply_inline_code_style(
        base.with_paragraph_gap(rems(0.45))
            .with_heading(|level| {
                let size = px(ANNOTATION_BODY_SIZE * crate::ui::markdown_heading_scale(level));
                StyleRefinement::default()
                    .text_size(size)
                    .font_weight(FontWeight::SEMIBOLD)
            }),
        StyleRefinement::default()
            .text_size(px(11.5))
            .bg(code_bg),
    )
        .with_code_block(
            StyleRefinement::default()
                .text_size(px(11.5))
                .rounded(RADIUS.control)
                .bg(code_bg),
        )
        .with_selection(soft_selection)
}

/// Render an annotation's Markdown comment body (with LaTeX math and callout extensions).
///
/// Selection is disabled on the read-only card surface so single-click selection and
/// double-click-to-edit bubble cleanly to the enclosing annotation card.
pub fn render_markdown_comment(
    id: impl Into<ElementId>,
    comment: &str,
    extensions: MarkdownExtensions,
    cx: &App,
) -> AnyElement {
    render_prepared_comment(id, markdown_editor::normalize_math(comment).into(), extensions, annotation_markdown_style(cx), false)
}

pub(crate) fn render_prepared_comment(
    id: impl Into<ElementId>,
    normalized: gpui_kit::SharedString,
    extensions: MarkdownExtensions,
    style: TextViewStyle,
    selectable: bool,
) -> AnyElement {
    let palette = crate::theme::palette();
    div()
        .w_full()
        .min_w_0()
        .text_size(px(ANNOTATION_BODY_SIZE))
        .line_height(relative(1.55))
        .text_color(gpui_kit::rgb(palette.text))
        .child(
            TextView::markdown(id, normalized)
                .selectable(selectable)
                .markdown_extensions(extensions)
                .on_link_click(|url, event, _, cx| {
                    let activate = match event {
                        ClickEvent::Mouse(click) => {
                            matches!(click.up.button, MouseButton::Left | MouseButton::Middle)
                        }
                        ClickEvent::Keyboard(_) => true,
                        ClickEvent::Touch(click) => !click.long_press,
                    };
                    if activate && !url.is_empty() {
                        cx.open_url(url);
                    }
                })
                .style(style)
                .text_size(px(ANNOTATION_BODY_SIZE)),
        )
        .into_any_element()
}

/// Shared 10px macOS-style solid highlight color dot for annotation rows.
pub fn color_dot(color_name: &str, palette: Palette) -> Div {
    let dot_color = highlight_dot_color(color_name, palette);
    let dot_ring = gpui_kit::rgba(if palette.is_dark() {
        0xffffff24
    } else {
        0x00000018
    });
    div()
        .mt(SPACING.inline_tight)
        .size(px(10.))
        .rounded_full()
        .flex_shrink_0()
        .bg(dot_color)
        .border_1()
        .border_color(dot_ring)
}

/// Shared unmasked annotation row container with subtle divider, neutral hover/selected
/// highlight, and a pixel-aligned hairline border while editing in place.
pub fn drawer_row(
    id: impl Into<ElementId>,
    selected: bool,
    editing: bool,
    palette: Palette,
) -> Stateful<Div> {
    let row_bg: Hsla = if editing {
        palette.elevated_surface().into()
    } else if selected {
        gpui_kit::rgb(palette.hover).into()
    } else {
        gpui_kit::rgba(0x00000000).into()
    };
    let hover_bg: Hsla = if editing {
        palette.elevated_surface().into()
    } else {
        gpui_kit::rgb(palette.hover).into()
    };

    div()
        .id(id)
        .w_full()
        .rounded(RADIUS.control)
        .bg(row_bg)
        .when(editing, |row| {
            // Compensate the 1px all-around border so the dot, quote, and text stay at
            // the exact same pixel coordinates when toggling between read and edit states.
            row.px(px(9.))
                .py(px(8.))
                .border_1()
                .border_color(palette.accent_alpha(0.45))
        })
        .when(!editing, |row| {
            row.px(px(10.))
                .py(px(9.))
                .border_b_1()
                .border_color(palette.subtle_divider())
        })
        .flex()
        .flex_row()
        .items_start()
        .flex_shrink_0()
        .min_w_0()
        .overflow_hidden()
        .gap(SPACING.inline)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
}

/// Seamless borderless Markdown source editor aligned with `render_markdown_comment`
/// so toggling between reading and editing causes zero text jump.
pub fn inline_textarea(state: &Entity<TextareaState>, palette: Palette) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .text_size(px(ANNOTATION_BODY_SIZE))
        .line_height(relative(1.55))
        .text_color(gpui_kit::rgb(palette.text))
        .child(Textarea::new(state))
        .into_any_element()
}
