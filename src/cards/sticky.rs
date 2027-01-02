//! Unified sticky note container shared across Card Wall, Markdown embeds, and Canvas nodes.
//!
//! Keeps paper color tokens, border restraint, typography, and Markdown/LaTeX body rendering
//! in one place so a card maintains a consistent visual identity everywhere it appears.

use super::model::{CardColor, CardPaperPalette};
use crate::theme::Palette;
use crate::ui::RADIUS;
use gpui_kit::{
    base::text::{MarkdownExtensions, TextView, TextViewStyle},
    *,
};

/// Rendering context hint for subtle spacing adjustments while keeping one visual identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StickySurfaceMode {
    /// Standalone tile on the Card Wall masonry grid.
    Wall,
    /// Inline block embed inside a Markdown document (Phase 2).
    #[allow(dead_code)]
    MarkdownEmbed,
    /// Sticky note node on the Canvas board (Phase 2).
    #[allow(dead_code)]
    CanvasNode,
}

/// Resolved visual tokens for a sticky note card.
#[derive(Clone, Debug)]
pub struct StickyCardStyle {
    pub paper: CardPaperPalette,
    pub font_family: SharedString,
    pub body_size: f32,
    pub is_dark: bool,
}

impl StickyCardStyle {
    pub fn resolve(
        color: CardColor,
        palette: Palette,
        use_handwritten: bool,
        markdown_font: &str,
        mode: StickySurfaceMode,
    ) -> Self {
        let is_dark = palette.is_dark();
        let paper = color.paper(is_dark);
        let font_family: SharedString =
            crate::theme::card_font_family(use_handwritten, markdown_font).into();
        let body_size = match mode {
            StickySurfaceMode::Wall => 14.0,
            StickySurfaceMode::MarkdownEmbed => 13.5,
            StickySurfaceMode::CanvasNode => 13.5,
        };
        Self {
            paper,
            font_family,
            body_size,
            is_dark,
        }
    }

    pub fn bg(&self) -> Hsla {
        gpui_kit::rgb(self.paper.bg).into()
    }

    pub fn border(&self) -> Hsla {
        gpui_kit::rgb(self.paper.border).into()
    }

    pub fn text(&self) -> Hsla {
        gpui_kit::rgb(self.paper.text).into()
    }

    pub fn muted(&self) -> Hsla {
        gpui_kit::rgb(self.paper.muted).into()
    }

    /// Subtle translucent code chip fill harmonious with any paper tint.
    pub fn code_bg(&self) -> Hsla {
        if self.is_dark {
            gpui_kit::rgba(0xffffff12).into()
        } else {
            gpui_kit::rgba(0x0000000b).into()
        }
    }

    /// Soft paper elevation shadow.
    pub fn shadow(&self, elevated: bool) -> Vec<BoxShadow> {
        let (alpha, y, blur) = if self.is_dark {
            if elevated {
                (0x4a, 4.0, 14.0)
            } else {
                (0x32, 2.0, 8.0)
            }
        } else if elevated {
            (0x16, 4.0, 14.0)
        } else {
            (0x0c, 1.5, 6.0)
        };
        vec![BoxShadow {
            color: gpui_kit::rgba(alpha).into(),
            offset: point(px(0.), px(y)),
            blur_radius: px(blur),
            spread_radius: px(0.),
            inset: false,
        }]
    }
}

/// Build a `TextViewStyle` tuned for sticky paper surfaces (preserves paper tone & card font).
pub fn sticky_markdown_style(style: &StickyCardStyle, cx: &App) -> TextViewStyle {
    let base = TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx));
    let base = markdown_editor::markdown_table_style(base);
    let soft_selection = base.selection().alpha(0.28);
    let body_size = style.body_size;
    let code_bg = style.code_bg();
    let paper_text = style.text();
    let font_family = style.font_family.clone();

    crate::ui::apply_inline_code_style(
        base.with_paragraph_gap(rems(0.5))
            .with_heading(move |level| {
                let scale = match level {
                    1 => 1.18,
                    2 => 1.10,
                    _ => 1.04,
                };
                StyleRefinement::default()
                    .font_family(font_family.clone())
                    .text_size(px(body_size * scale))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(paper_text)
            }),
        StyleRefinement::default()
            .text_size(px((body_size - 1.5).max(11.0)))
            .bg(code_bg),
    )
    .with_code_block(
        StyleRefinement::default()
            .text_size(px((body_size - 1.5).max(11.0)))
            .rounded(RADIUS.control)
            .bg(code_bg),
    )
    .with_selection(soft_selection)
}

/// Render the Markdown + LaTeX + task-list body inside any sticky note surface.
pub fn render_sticky_body(
    id: impl Into<ElementId>,
    body: &str,
    style: &StickyCardStyle,
    extensions: MarkdownExtensions,
    on_link: impl Fn(&str, &mut Window, &mut App) + Send + Sync + 'static,
    cx: &App,
) -> AnyElement {
    let normalized: SharedString = markdown_editor::normalize_math(body).into();
    let tv_style = sticky_markdown_style(style, cx);
    div()
        .w_full()
        .min_w_0()
        .font_family(style.font_family.clone())
        .text_size(px(style.body_size))
        .line_height(relative(1.62))
        .text_color(style.text())
        .child(
            TextView::markdown(id, normalized)
                .selectable(false)
                .markdown_extensions(extensions)
                .on_link_click(move |url, event, window, cx| {
                    let activate = match event {
                        ClickEvent::Mouse(click) => {
                            matches!(click.up.button, MouseButton::Left | MouseButton::Middle)
                        }
                        ClickEvent::Keyboard(_) => true,
                        ClickEvent::Touch(click) => !click.long_press,
                    };
                    if activate && !url.is_empty() {
                        on_link(url, window, cx);
                    }
                })
                .style(tv_style)
                .text_size(px(style.body_size)),
        )
        .into_any_element()
}

/// Shared compact 14px circular paper-color swatch used in quick composer, inline editor,
/// hover action bar, and color filter chips.
pub fn paper_color_dot(
    id: impl Into<ElementId>,
    color: CardColor,
    selected: bool,
    dark: bool,
    accent: u32,
) -> Stateful<Div> {
    let paper = color.paper(dark);
    let ring: Hsla = if selected {
        gpui_kit::rgb(accent).into()
    } else if dark {
        gpui_kit::rgba(0xffffff2c).into()
    } else {
        gpui_kit::rgba(0x00000022).into()
    };

    div()
        .id(id)
        .size(px(14.))
        .rounded_full()
        .flex_shrink_0()
        .cursor_pointer()
        .bg(gpui_kit::rgb(paper.dot))
        .border_1()
        .border_color(ring)
}
