//! Shared property type icons and colored pill presentation used by Markdown frontmatter and Database views.

use folio_properties::PropertyType;
use gpui_kit::{assets::IconName, base::StyledExt, prelude::FluentBuilder, *};

use super::{RADIUS, SPACING, TAG_COLORS};

pub(crate) fn property_type_icon(ty: PropertyType) -> IconName {
    match ty {
        PropertyType::Text => IconName::TextAlignStart,
        PropertyType::Number => IconName::Sigma,
        PropertyType::Select => IconName::CircleDot,
        PropertyType::MultiSelect => IconName::List,
        PropertyType::Date => IconName::Clock,
        PropertyType::Bool => IconName::ListTodo,
        PropertyType::Url => IconName::Link,
    }
}

pub(crate) fn pill_colors(color: u8, dark: bool) -> (Rgba, Rgba) {
    let (_, bg_hex, fg_hex) = TAG_COLORS[(color as usize) % TAG_COLORS.len()];
    let bg = gpui_kit::rgb(bg_hex).opacity(if dark { 0.22 } else { 0.58 });
    let fg = gpui_kit::rgb(if dark { bg_hex } else { fg_hex });
    (bg, fg)
}

pub(crate) fn render_colored_pill(
    text: &str,
    color: u8,
    prefix: Option<&str>,
    dark: bool,
    font_size: f32,
) -> AnyElement {
    let (bg, fg) = pill_colors(color, dark);
    let is_tag = prefix.is_some();
    div()
        .h(px(21.))
        .px(SPACING.inset_compact)
        .map(|d| if is_tag { d.rounded_full() } else { d.rounded(RADIUS.chip) })
        .bg(bg)
        .flex()
        .items_center()
        .gap(SPACING.inline_tight)
        .max_w_full()
        .flex_shrink_0()
        .overflow_hidden()
        .text_size(px(font_size))
        .font_medium()
        .text_color(fg)
        .when_some(prefix, |d, p| {
            d.child(div().text_color(fg.opacity(0.65)).child(p.to_owned()))
        })
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(text.to_owned()),
        )
        .into_any_element()
}
