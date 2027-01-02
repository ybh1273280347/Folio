//! Unified sticky note container shared across Card Wall, Markdown embeds, and Canvas nodes.
//!
//! Keeps paper color tokens, border restraint, typography, and Markdown/LaTeX body rendering
//! in one place so a card maintains a consistent visual identity everywhere it appears.

use super::model::{
    CARD_CHAR_LIMIT, CardColor, CardDocument, CardPaperPalette, format_card_time,
    measure_card_length,
};
use crate::i18n::cards as copy;
use crate::math::{MathDisplaySize, MathRenderer};
use crate::theme::Palette;
use crate::ui::RADIUS;
use gpui_kit::{
    assets::IconName,
    base::text::{MarkdownExtensions, TextView, TextViewStyle},
    component::{
        Icon,
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder,
    *,
};
use markdown_editor::{BlockEditor, BlockEditorState, BlockEditorStyle, InputRule, SubmitPolicy};

pub fn commit_topic_input(
    input: &Entity<InputState>,
    event: &InputEvent,
    topics: &mut Vec<String>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let value = input.read(cx).value();
    let submit = match event {
        InputEvent::Change => value.contains([',', '，', ';', '；']) || value.ends_with(' '),
        InputEvent::PressEnter { .. } => true,
        _ => false,
    };
    if !submit || value.trim().is_empty() {
        return false;
    }
    let changed = super::push_topics_from_input(topics, &value);
    input.update(cx, |state, cx| state.set_value(String::new(), window, cx));
    changed
}

/// Rendering context hint for subtle spacing adjustments while keeping one visual identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StickySurfaceMode {
    /// Standalone tile on the Card Wall masonry grid.
    Wall,
    /// Inline block embed inside a Markdown document.
    MarkdownEmbed,
    /// Sticky note node on the Canvas board.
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

/// Curated "tweet-grade" WYSIWYG Markdown input rules for card notes.
///
/// Intentionally keeps lightweight inline formatting, links, math, short headings,
/// lists, task checkboxes, and blockquotes while excluding heavy document constructs
/// (tables, fenced code blocks, footnotes, horizontal rules, folding containers)
/// so sticky note editing stays nimble and free of complex layout edge cases.
pub fn card_tweet_input_rules() -> Vec<InputRule> {
    vec![
        InputRule::inline_marks(),
        InputRule::math(),
        InputRule::link(),
        InputRule::bullet_list(),
        InputRule::ordered_list(),
        InputRule::task_item(),
        InputRule::blockquote(),
        InputRule::heading(),
    ]
}

/// Lightweight Markdown extensions for cards: math typesetting only (no callout/fold chrome).
pub fn card_math_extensions(math: &Entity<MathRenderer>, cx: &App) -> MarkdownExtensions {
    MarkdownExtensions::default()
        .plugin(math.read(cx).plugin(false, math.clone(), MathDisplaySize::Markdown))
        .plugin(math.read(cx).plugin(true, math.clone(), MathDisplaySize::Markdown))
}

/// Build a lightweight tweet-grade WYSIWYG `BlockEditorState` tuned for a sticky note surface.
pub fn new_tweet_card_editor(
    math: &Entity<MathRenderer>,
    style: &StickyCardStyle,
    palette: Palette,
    window: &mut Window,
    cx: &mut App,
) -> Entity<BlockEditorState> {
    let extensions = card_math_extensions(math, cx);
    let state = cx.new(|cx| {
        let mut editor = BlockEditorState::new(window, cx)
            .with_submit_policy(SubmitPolicy::ModifiedEnter)
            .with_input_rules(card_tweet_input_rules());
        let _ = editor.set_markdown_extensions(extensions, cx);
        editor
    });
    sync_tweet_card_editor_style(&state, style, palette, cx);
    state
}

/// Sync paper foreground, muted ink, caret, code chip fill, and card typography onto a card editor.
pub fn sync_tweet_card_editor_style(
    editor: &Entity<BlockEditorState>,
    style: &StickyCardStyle,
    palette: Palette,
    cx: &mut App,
) {
    let text_color = style.text();
    let muted_color = style.muted();
    let caret_color: Hsla = gpui_kit::rgb(palette.accent).into();
    let code_bg = style.code_bg();
    let body_size = style.body_size;
    let font_family = style.font_family.clone();

    editor.update(cx, |state, cx| {
        state.set_editor_style(
            BlockEditorStyle::default()
                .with_foreground(text_color)
                .with_muted_foreground(muted_color)
                .with_caret(caret_color),
            cx,
        );
        let inline_code = StyleRefinement::default()
            .text_size(px((body_size - 1.5).max(11.0)))
            .bg(code_bg);
        let block_code = StyleRefinement::default()
            .text_size(px((body_size - 1.5).max(11.0)))
            .rounded(RADIUS.control)
            .bg(code_bg);
        state.set_code_styles(inline_code, block_code, cx);
        state.set_typography_styles(
            rems(0.5),
            move |level| {
                let scale = match level {
                    1 => 1.18,
                    2 => 1.10,
                    _ => 1.04,
                };
                StyleRefinement::default()
                    .font_family(font_family.clone())
                    .text_size(px(body_size * scale))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text_color)
            },
            cx,
        );
    });
}

/// Render a card note embedded inside a Markdown document (`![](path.card.md)`).
///
/// Matches the unified sticky paper visual identity: low-saturation tinted surface,
/// subtle `随想 · date` header, restrained top-right `↗` jump button (omitted in PDF export),
/// Markdown + LaTeX body, and understated `#topic` footer. Double-clicking enters in-place editing.
#[allow(clippy::too_many_arguments)]
pub fn render_markdown_embed_card(
    id: impl Into<ElementId>,
    card: Option<&CardDocument>,
    fallback_label: &str,
    palette: Palette,
    use_handwritten: bool,
    markdown_font: &str,
    extensions: MarkdownExtensions,
    interactive: bool,
    on_start_edit: Option<Box<dyn Fn(&mut Window, &mut App) + 'static>>,
    on_open_source: impl Fn(&mut Window, &mut App) + 'static,
    on_link: impl Fn(&str, &mut Window, &mut App) + Send + Sync + 'static,
    cx: &App,
) -> AnyElement {
    let elem_id: ElementId = id.into();
    let color = card.map_or(CardColor::Sand, |c| c.color);
    let style = StickyCardStyle::resolve(
        color,
        palette,
        use_handwritten,
        markdown_font,
        StickySurfaceMode::MarkdownEmbed,
    );
    let hover_chip: Hsla = if style.is_dark {
        gpui_kit::rgba(0xffffff14).into()
    } else {
        gpui_kit::rgba(0x0000000c).into()
    };

    let header_meta = match card {
        Some(doc) if doc.sort_timestamp > 0 => {
            let formatted = format_card_time(doc.sort_timestamp);
            if formatted.is_empty() {
                copy::EMBED_BADGE.get().to_owned()
            } else {
                format!("{} · {formatted}", copy::EMBED_BADGE.get())
            }
        }
        _ => copy::EMBED_BADGE.get().to_owned(),
    };

    let open_btn = interactive.then(|| {
        let btn_id: ElementId = format!("{elem_id:?}-open").into();
        let tip_id: ElementId = format!("{elem_id:?}-open-tip").into();
        let muted = style.muted();
        let text_fg = style.text();
        folio_ui::with_folio_tooltip(
            tip_id,
            "md-card-embed",
            copy::ACTION_OPEN_SOURCE.get(),
            div()
                .id(btn_id)
                .size(px(24.))
                .rounded(RADIUS.control)
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(muted)
                .hover(move |s| s.bg(hover_chip).text_color(text_fg))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_open_source(window, cx);
                })
                .child(crate::ui::icon(IconName::ExternalLink).size(px(12.5))),
        )
    });

    let body_el = match card {
        Some(doc) if !doc.body.trim().is_empty() => {
            let body_id: ElementId = format!("{elem_id:?}-body").into();
            render_sticky_body(body_id, &doc.body, &style, extensions, on_link, cx)
        }
        Some(_) => div()
            .text_size(px(style.body_size))
            .text_color(style.muted())
            .child(fallback_label.to_owned())
            .into_any_element(),
        None => div()
            .text_size(px(12.5))
            .text_color(style.muted())
            .child(format!("{} ({fallback_label})", copy::EMBED_MISSING.get()))
            .into_any_element(),
    };

    let topics = card.map(|c| c.topics.as_slice()).unwrap_or(&[]);

    div()
        .id(elem_id)
        .w_full()
        .my(px(4.))
        .rounded(RADIUS.card)
        .bg(style.bg())
        .border_1()
        .border_color(style.border())
        .shadow(style.shadow(false))
        .px(px(16.))
        .py(px(12.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .when(interactive, |el| {
            el.when_some(on_start_edit, |el, start_edit| {
                el.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    if event.click_count >= 2 {
                        cx.stop_propagation();
                        start_edit(window, cx);
                    }
                })
            })
        })
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(style.muted())
                        .child(crate::ui::icon(IconName::StickyNote).size(px(12.5)))
                        .child(header_meta),
                )
                .children(open_btn),
        )
        .child(body_el)
        .when(!topics.is_empty(), |el| {
            el.child(
                div()
                    .w_full()
                    .pt(px(2.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .children(topics.iter().map(|topic| {
                        div()
                            .text_size(px(12.))
                            .text_color(style.muted())
                            .child(format!("#{topic}"))
                    })),
            )
        })
        .into_any_element()
}

/// Render an in-place tweet-grade WYSIWYG sticky note editor shared by Markdown embeds
/// and Canvas sticky nodes. Includes paper color swatches, updated timestamp, inline `#topic`
/// editing, and soft length indicator while stopping pointer/scroll propagation.
#[allow(clippy::too_many_arguments)]
pub fn render_sticky_inline_editor(
    id: impl Into<ElementId>,
    editor: &Entity<BlockEditorState>,
    color: CardColor,
    timestamp: i64,
    topics: &[String],
    topic_input: &Entity<InputState>,
    palette: Palette,
    use_handwritten: bool,
    markdown_font: &str,
    mode: StickySurfaceMode,
    on_color: impl Fn(CardColor, &mut Window, &mut App) + Clone + 'static,
    on_remove_topic: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
    on_save: impl Fn(&mut Window, &mut App) + 'static,
    on_cancel: impl Fn(&mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    let elem_id: ElementId = id.into();
    let style = StickyCardStyle::resolve(color, palette, use_handwritten, markdown_font, mode);
    let draft_text = editor.read(cx).model().source();
    let metrics = measure_card_length(&draft_text);
    let over_limit = metrics.exceeds_limit();
    let counter_fg: Hsla = if over_limit {
        gpui_kit::rgb(0xc8553d).into()
    } else {
        style.muted()
    };
    let chip_bg: Hsla = if style.is_dark {
        gpui_kit::rgba(0xffffff12).into()
    } else {
        gpui_kit::rgba(0x0000000b).into()
    };
    let hover_chip: Hsla = if style.is_dark {
        gpui_kit::rgba(0xffffff16).into()
    } else {
        gpui_kit::rgba(0x0000000c).into()
    };
    let accent: Hsla = gpui_kit::rgb(palette.accent).into();
    let cancel_on_esc = on_cancel.clone();

    let header_meta = if timestamp > 0 {
        let formatted = format_card_time(timestamp);
        if formatted.is_empty() {
            copy::EMBED_BADGE.get().to_owned()
        } else {
            format!("{} · {formatted}", copy::EMBED_BADGE.get())
        }
    } else {
        copy::EMBED_BADGE.get().to_owned()
    };

    let color_dots = CardColor::ALL.into_iter().map(|c| {
        let on_color = on_color.clone();
        let dot_id: ElementId = format!("{elem_id:?}-color-{}", c.as_key()).into();
        paper_color_dot(dot_id, c, c == color, style.is_dark, palette.accent)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                on_color(c, window, cx);
            })
    });

    let mut topic_row = div()
        .w_full()
        .pt(px(2.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(6.))
        .gap_y(px(5.));

    for (idx, topic) in topics.iter().enumerate() {
        let topic_rm = topic.clone();
        let on_rm = on_remove_topic.clone();
        let muted = style.muted();
        let text_col = style.text();
        topic_row = topic_row.child(
            div()
                .id(ElementId::from(format!("{elem_id:?}-topic-{idx}")))
                .px(px(7.))
                .py(px(2.))
                .rounded(RADIUS.chip)
                .bg(chip_bg)
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(11.5))
                .text_color(text_col)
                .child(format!("#{topic}"))
                .child(
                    div()
                        .id(ElementId::from(format!("{elem_id:?}-topic-rm-{idx}")))
                        .cursor_pointer()
                        .text_color(muted)
                        .hover(move |s| s.text_color(text_col))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            on_rm(topic_rm.clone(), window, cx);
                        })
                        .child(Icon::new(IconName::Close).size(px(10.))),
                ),
        );
    }

    topic_row = topic_row.child(
        div()
            .w(px(96.))
            .min_w(px(76.))
            .text_size(px(11.5))
            .text_color(style.text())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Input::new(topic_input)
                    .appearance(false)
                    .bordered(false)
                    .px_0()
                    .py_0()
                    .h(px(20.)),
            ),
    );

    div()
        .id(elem_id.clone())
        .w_full()
        .rounded(RADIUS.card)
        .bg(style.bg())
        .border_1()
        .border_color(accent.opacity(0.45))
        .shadow(style.shadow(true))
        .px(px(14.))
        .py(px(11.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .on_key_down(move |ev: &KeyDownEvent, window, cx| {
            if ev.keystroke.key == "escape" {
                cx.stop_propagation();
                cancel_on_esc(window, cx);
            }
        })
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(11.5))
                        .text_color(style.muted())
                        .child(crate::ui::icon(IconName::StickyNote).size(px(12.)))
                        .child(header_meta),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .children(color_dots),
                ),
        )
        .child(
            div()
                .w_full()
                .min_h(px(72.))
                .font_family(style.font_family.clone())
                .text_size(px(style.body_size))
                .line_height(relative(1.6))
                .text_color(style.text())
                .child(BlockEditor::new(editor)),
        )
        .child(topic_row)
        .child(
            div()
                .w_full()
                .pt(px(2.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(counter_fg)
                        .child(format!("{}/{CARD_CHAR_LIMIT}", metrics.effective_chars)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .id(ElementId::from(format!("{elem_id:?}-cancel")))
                                .px(px(9.))
                                .py(px(3.))
                                .rounded(RADIUS.control)
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(style.muted())
                                .hover(move |s| s.bg(hover_chip))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_cancel(window, cx);
                                })
                                .child(copy::ACTION_CANCEL.get()),
                        )
                        .child(
                            div()
                                .id(ElementId::from(format!("{elem_id:?}-save")))
                                .px(px(10.))
                                .py(px(3.))
                                .rounded(RADIUS.control)
                                .cursor_pointer()
                                .bg(accent)
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(gpui_kit::rgb(0xffffff))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_save(window, cx);
                                })
                                .child(copy::ACTION_SAVE.get()),
                        ),
                ),
        )
        .into_any_element()
}

/// Render a card note placed on the Canvas board as a unified sticky note node.
///
/// Reuses the exact same paper palette, border restraint, and typography as Card Wall and
/// Markdown embeds, scaled smoothly with `zoom`. Navigation and hover previews stay scoped
/// strictly to the caller-provided `open_button` in the top-right corner.
#[allow(clippy::too_many_arguments)]
pub fn render_canvas_sticky_card(
    id: impl Into<ElementId>,
    card: Option<&CardDocument>,
    fallback_label: &str,
    local_tl: Point<Pixels>,
    sw: f32,
    sh: f32,
    zoom: f32,
    selected: bool,
    opacity: f32,
    palette: Palette,
    use_handwritten: bool,
    markdown_font: &str,
    extensions: MarkdownExtensions,
    open_button: AnyElement,
    cx: &App,
) -> AnyElement {
    let elem_id: ElementId = id.into();
    let color = card.map_or(CardColor::Wheat, |c| c.color);
    let mut style = StickyCardStyle::resolve(
        color,
        palette,
        use_handwritten,
        markdown_font,
        StickySurfaceMode::CanvasNode,
    );
    style.body_size = (style.body_size * zoom).clamp(9.5, 22.0);

    let border_color: Hsla = if selected {
        gpui_kit::rgb(palette.accent).into()
    } else {
        style.border()
    };

    let show_content = zoom >= 0.35;
    let pad_x = (14.0 * zoom).clamp(6.0, 20.0);
    let pad_y = (11.0 * zoom).clamp(5.0, 16.0);
    let header_font = (11.5 * zoom).clamp(8.5, 14.5);
    let topic_font = (11.0 * zoom).clamp(8.5, 13.5);
    let radius = (8.0 * zoom).clamp(4.0, 12.0);
    let topics = card.map(|c| c.topics.as_slice()).unwrap_or(&[]);

    div()
        .id(elem_id.clone())
        .absolute()
        .left(local_tl.x)
        .top(local_tl.y)
        .w(px(sw))
        .h(px(sh))
        .rounded(px(radius))
        .bg(style.bg())
        .border_1()
        .border_color(border_color)
        .shadow(style.shadow(selected))
        .opacity(opacity.clamp(0.0, 1.0))
        .overflow_hidden()
        .flex()
        .flex_col()
        .when(show_content, |card_el| {
            let body_el = match card {
                Some(doc) if !doc.body.trim().is_empty() => {
                    let body_id: ElementId = format!("{elem_id:?}-canvas-body").into();
                    render_sticky_body(body_id, &doc.body, &style, extensions, |_, _, _| {}, cx)
                }
                Some(_) => div()
                    .text_size(px(style.body_size))
                    .text_color(style.muted())
                    .child(fallback_label.to_owned())
                    .into_any_element(),
                None => div()
                    .text_size(px(header_font))
                    .text_color(style.muted())
                    .child(copy::EMBED_MISSING.get())
                    .into_any_element(),
            };

            let header_label = match card {
                Some(doc) if sw >= 185.0 && doc.sort_timestamp > 0 => {
                    let formatted = format_card_time(doc.sort_timestamp);
                    if formatted.is_empty() {
                        copy::EMBED_BADGE.get().to_owned()
                    } else {
                        format!("{} · {formatted}", copy::EMBED_BADGE.get())
                    }
                }
                _ => copy::EMBED_BADGE.get().to_owned(),
            };

            card_el
                .px(px(pad_x))
                .py(px(pad_y))
                .gap(px((6.0 * zoom).clamp(3.0, 10.0)))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px((4.5 * zoom).clamp(2.5, 6.0)))
                                .text_size(px(header_font))
                                .text_color(style.muted())
                                .child(
                                    crate::ui::icon(IconName::StickyNote)
                                        .size(px((11.5 * zoom).clamp(8.5, 14.0))),
                                )
                                .child(header_label),
                        )
                        .child(open_button),
                )
                .child(div().flex_1().min_h_0().overflow_hidden().child(body_el))
                .when(!topics.is_empty() && sh >= 110.0, |el| {
                    el.child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px((6.0 * zoom).clamp(3.0, 9.0)))
                            .children(topics.iter().take(4).map(|topic| {
                                div()
                                    .text_size(px(topic_font))
                                    .text_color(style.muted())
                                    .child(format!("#{topic}"))
                            })),
                    )
                })
        })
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

#[cfg(test)]
mod tests {
    use super::card_tweet_input_rules;
    use markdown_editor::InputRule;

    #[test]
    fn tweet_input_rules_exclude_heavy_document_blocks() {
        let rules = card_tweet_input_rules();
        assert!(rules.contains(&InputRule::inline_marks()));
        assert!(rules.contains(&InputRule::math()));
        assert!(rules.contains(&InputRule::task_item()));
        assert!(rules.contains(&InputRule::link()));
        assert!(!rules.contains(&InputRule::table()));
        assert!(!rules.contains(&InputRule::code_fence()));
        assert!(!rules.contains(&InputRule::footnote()));
        assert!(!rules.contains(&InputRule::horizontal_rule()));
    }
}
