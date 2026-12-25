use gpui::{Div, FontWeight, Hsla, ParentElement as _, Pixels, SharedString, Styled as _, div, px};

use gpui_kit::base::{SemanticThemeTokens, Theme, text::{TextViewStyle, editor_host::RenderContext}};

/// Shared table presentation for the editor and read-only Markdown views.
pub fn markdown_table_style(style: TextViewStyle) -> TextViewStyle {
    let divider = style.divider();
    let mut table = gpui::StyleRefinement::default().border_0().bg(gpui::transparent_black());
    table.overflow.x = Some(gpui::Overflow::Scroll);
    let head = style.table_head().clone().bg(gpui::transparent_black()).border_color(divider);
    let cell = style.table_cell().clone().border_color(gpui::transparent_black());
    style.with_divider(divider.opacity(0.5))
        .with_table(table)
        .with_table_head(head)
        .with_table_cell(cell)
}

pub(crate) fn markdown_render_context(cx: &gpui::App) -> RenderContext {
    let context = RenderContext::from_app(cx);
    let accent = Theme::global(cx).tokens.colors.primary;
    let style = markdown_table_style(context.style().clone())
        .with_link(accent).with_link_hover(accent);
    context.with_style(style)
}

/// Persistent block-level visual styling (Notion-style foreground text color & block background).
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct BlockStyle {
    /// Foreground text color as normalized `#rrggbb` hex string.
    pub text_color: Option<SharedString>,
    /// Background color name (`yellow`, `green`, `blue`, `pink`, `orange`) or normalized `#rrggbb` hex.
    pub bg_color: Option<SharedString>,
}

/// Theme-adaptive opaque block background RGB for Folio's 5 existing highlight color names.
pub fn block_bg_rgb(name: &str, is_dark: bool) -> Option<u32> {
    match (name, is_dark) {
        ("yellow", false) => Some(0xfef9c3),
        ("green", false) => Some(0xdcfce7),
        ("blue", false) => Some(0xe0f2fe),
        ("pink", false) => Some(0xfce7f3),
        ("orange", false) => Some(0xffedd5),
        ("yellow", true) => Some(0x3b341c),
        ("green", true) => Some(0x1b3326),
        ("blue", true) => Some(0x1a2e40),
        ("pink", true) => Some(0x3a2030),
        ("orange", true) => Some(0x3d291a),
        _ => None,
    }
}

fn normalize_style_hex(raw: &str) -> Option<String> {
    let hex = raw.trim().strip_prefix('#')?;
    let expanded = match hex.len() {
        3 if hex.chars().all(|c| c.is_ascii_hexdigit()) => {
            let mut cs = hex.chars();
            let (r, g, b) = (cs.next()?, cs.next()?, cs.next()?);
            format!("{r}{r}{g}{g}{b}{b}")
        }
        6 if hex.chars().all(|c| c.is_ascii_hexdigit()) => hex.to_owned(),
        _ => return None,
    };
    Some(format!("#{}", expanded.to_ascii_lowercase()))
}

fn parse_style_hex_rgb(raw: &str) -> Option<u32> {
    let norm = normalize_style_hex(raw)?;
    u32::from_str_radix(&norm[1..], 16).ok()
}

fn is_named_block_bg(name: &str) -> bool {
    matches!(name, "yellow" | "green" | "blue" | "pink" | "orange")
}

impl BlockStyle {
    pub fn is_empty(&self) -> bool {
        self.text_color.is_none() && self.bg_color.is_none()
    }

    /// Format as a single-line CommonMark HTML comment (`<!-- folio:... -->`).
    pub fn format_comment(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(color) = &self.text_color
            && let Some(norm) = normalize_style_hex(color)
        {
            parts.push(format!("color={norm}"));
        }
        if let Some(bg) = &self.bg_color {
            let trimmed = bg.trim().to_ascii_lowercase();
            if is_named_block_bg(&trimmed) {
                parts.push(format!("bg={trimmed}"));
            } else if let Some(norm) = normalize_style_hex(&trimmed) {
                parts.push(format!("bg={norm}"));
            }
        }
        if parts.is_empty() {
            None
        } else {
            Some(format!("<!-- folio:{} -->", parts.join(" ")))
        }
    }

    /// Parse a single-line `<!-- folio:... -->` metadata comment.
    pub fn parse_comment(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let inner = trimmed.strip_prefix("<!--")?.strip_suffix("-->")?.trim();
        let attrs = inner.strip_prefix("folio:")?.trim();
        let mut style = Self::default();
        for token in attrs.split_whitespace() {
            let Some((key, val)) = token.split_once('=') else {
                continue;
            };
            match key {
                "color" => {
                    if let Some(norm) = normalize_style_hex(val) {
                        style.text_color = Some(norm.into());
                    }
                }
                "bg" => {
                    let lower = val.trim().to_ascii_lowercase();
                    if is_named_block_bg(&lower) {
                        style.bg_color = Some(lower.into());
                    } else if let Some(norm) = normalize_style_hex(&lower) {
                        style.bg_color = Some(norm.into());
                    }
                }
                _ => {}
            }
        }
        (!style.is_empty()).then_some(style)
    }

    /// If `raw` begins with a `<!-- folio:... -->\r?\n` line, return the parsed
    /// style and the byte length of that leading line (including its newline).
    pub(crate) fn strip_comment_prefix(raw: &str) -> Option<(Self, usize)> {
        let nl = raw.find('\n')?;
        let line = raw[..nl].strip_suffix('\r').unwrap_or(&raw[..nl]);
        let style = Self::parse_comment(line)?;
        Some((style, nl + 1))
    }

    /// Resolve foreground text color adapted to light/dark themes.
    pub fn resolve_text_color(&self, is_dark: bool) -> Option<Hsla> {
        let rgb = parse_style_hex_rgb(self.text_color.as_deref()?)?;
        let mut hsla: Hsla = gpui::rgb(rgb).into();
        if is_dark && hsla.l < 0.62 {
            // Lift dark-ink presets so they stay crisp on dark surfaces.
            hsla.l = (hsla.l + 0.24).clamp(0.64, 0.78);
            hsla.s = (hsla.s * 0.92).min(1.0);
        }
        Some(hsla)
    }

    /// Resolve block background fill adapted to light/dark themes.
    pub fn resolve_bg_color(&self, is_dark: bool) -> Option<Hsla> {
        let bg = self.bg_color.as_deref()?;
        if let Some(rgb) = block_bg_rgb(bg, is_dark) {
            return Some(gpui::rgb(rgb).into());
        }
        let rgb = parse_style_hex_rgb(bg)?;
        let hsla: Hsla = gpui::rgb(rgb).into();
        Some(hsla.opacity(if is_dark { 0.24 } else { 0.20 }))
    }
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
