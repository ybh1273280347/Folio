use gpui::{Div, FontWeight, Hsla, ParentElement as _, Pixels, SharedString, Styled as _, div, px};

use gpui_kit::base::{SemanticThemeTokens, Theme, text::{TextViewStyle, editor_host::RenderContext}};

/// Shared table presentation for the editor and read-only Markdown views.
pub fn markdown_table_style(style: TextViewStyle, cx: &gpui::App) -> TextViewStyle {
    let divider = gpui::component::Theme::global(cx).table_row_border;
    let mut table = gpui::StyleRefinement::default().border_0().bg(gpui::transparent_black());
    table.overflow.x = Some(gpui::Overflow::Scroll);
    let head = style.table_head().clone().bg(gpui::transparent_black()).border_color(divider);
    let cell = style.table_cell().clone().border_color(gpui::transparent_black());
    // Base uses the default rule color for body rows and horizontal rules.
    let quote = style.blockquote_style().clone().border_color(style.border());
    style.with_blockquote_style(quote)
        .with_border(divider.opacity(0.5))
        .with_table(table)
        .with_table_head(head)
        .with_table_cell(cell)
}

pub(crate) fn markdown_render_context(cx: &gpui::App) -> RenderContext {
    let context = RenderContext::from_app(cx);
    let accent = Theme::global(cx).tokens.colors.primary;
    let style = markdown_table_style(context.style().clone(), cx)
        .with_link(accent).with_link_hover(accent);
    context.with_style(style)
}

/// Presentation for a `[!name]` / `[!name]-` / `[!name]+` callout block.
#[derive(Clone, Debug, PartialEq)]
pub struct CalloutStyle {
    pub name: SharedString,
    pub title: SharedString,
    pub color: Hsla,
}

/// Shared callout outer frame used by both `[!name]` and foldable `[!name]-`/`[!name]+`.
pub fn callout_container(color: Hsla) -> Div {
    div()
        .relative()
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(color.opacity(0.22))
        .bg(color.opacity(0.06))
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
                .bg(color),
        )
}

/// Shared callout badge header used by both `[!name]` and foldable `[!name]-`/`[!name]+`.
pub fn callout_header(title: SharedString, color: Hsla) -> Div {
    div()
        .text_color(color)
        .font_weight(FontWeight::SEMIBOLD)
        .child(title)
}

/// Presentation seam for [`super::BlockEditor`]. Private fields, `with_*`
/// setters and readers (ARCHITECTURE.md invariant 12). Unset colours are
/// transparent and are filled from the theme tokens by [`Self::resolved`],
/// mirroring `InputEditorStyle::resolved`.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockEditorStyle {
    foreground: Hsla,
    muted_foreground: Hsla,
    caret: Hsla,
    caret_width: Pixels,
    selection: Hsla,
    composition_underline: Hsla,
}

impl Default for BlockEditorStyle {
    fn default() -> Self {
        let unset = Hsla::transparent_black();
        Self {
            foreground: unset,
            muted_foreground: unset,
            caret: unset,
            caret_width: crate::support::CURSOR_WIDTH,
            selection: unset,
            composition_underline: unset,
        }
    }
}

macro_rules! style_field {
    ($with:ident, $get:ident, $ty:ty) => {
        pub fn $with(mut self, value: $ty) -> Self {
            self.$get = value;
            self
        }
        pub fn $get(&self) -> $ty {
            self.$get
        }
    };
}

impl BlockEditorStyle {
    style_field!(with_foreground, foreground, Hsla);
    style_field!(with_muted_foreground, muted_foreground, Hsla);
    style_field!(with_caret, caret, Hsla);
    style_field!(with_caret_width, caret_width, Pixels);
    style_field!(with_selection, selection, Hsla);
    style_field!(with_composition_underline, composition_underline, Hsla);

    /// Whether no selection colour was set, so the view uses the text
    /// renderer's own (`TextViewStyle::selection`).
    pub(crate) fn selection_is_default(&self) -> bool {
        self.selection.a == 0.
    }

    /// Fill unset colours from the active palette.
    pub fn resolved(&self, tokens: &SemanticThemeTokens) -> Self {
        let colors = &tokens.colors;
        let or = |value: Hsla, fallback: Hsla| if value.a == 0. { fallback } else { value };
        let foreground = or(self.foreground, colors.foreground);
        Self {
            foreground,
            muted_foreground: or(self.muted_foreground, colors.muted_foreground),
            caret: or(self.caret, foreground),
            composition_underline: or(self.composition_underline, foreground),
            ..self.clone()
        }
    }
}
