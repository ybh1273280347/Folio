//! Native in-process live math preview floating card for `.tex` editors,
//! powered by Folio's `MathRenderer` (`latex-rust`) with project custom macro expansion.

use crate::math::{MathPreview, MathRenderer};
use crate::math_layout::MathLayout;
use crate::ui::{RADIUS, SPACING};
use folio_latex_core::editing;
use folio_latex_core::index::MacroDef;
use gpui_kit::{component::input::EditorState, prelude::FluentBuilder, *};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// Render a floating live math preview overlay when the editor is focused and
/// its caret sits inside a LaTeX math expression (`$...$`, `$$...$$`, `\[...\]`,
/// `equation`, `align`, etc.). Returns `None` outside math.
pub(crate) fn render_live_math_card(
    editor: &Entity<EditorState>,
    math: &Entity<MathRenderer>,
    macros: &[MacroDef],
    last_good: &Rc<RefCell<Option<Arc<MathLayout>>>>,
    window: &Window,
    cx: &App,
) -> Option<AnyElement> {
    let ed = editor.read(cx);
    if !ed.focus_handle(cx).is_focused(window) {
        return None;
    }
    let text = ed.value().to_string();
    let offset = ed.selected_range().start;
    let found = editing::math_at_cursor(&text, offset)?;
    let expanded = editing::expand_macros(&found.latex, macros);

    let renderer = math.read(cx);
    let scale = renderer.preview_scale(found.display);
    let preview = {
        let mut guard = last_good.borrow_mut();
        renderer.preview(&expanded, found.display, &mut guard)
    };

    let (body, is_stale) = match preview {
        MathPreview::Ready(layout) => (paint_layout(layout, scale, 1.0), false),
        MathPreview::Stale(layout) => (paint_layout(layout, scale, 0.42), true),
        MathPreview::Empty | MathPreview::Pending | MathPreview::Failed => return None,
    };

    let palette = crate::theme::palette();
    let card = div()
        .id("latex-live-math-preview")
        .absolute()
        .right(SPACING.inset_surface)
        .bottom(px(36.))
        .max_w(px(520.))
        .max_h(px(220.))
        .overflow_hidden()
        .px(SPACING.inset)
        .py(SPACING.stack_tight)
        .rounded(RADIUS.control)
        .bg(palette.elevated_surface())
        .border_1()
        .border_color(palette.card_border())
        .shadow_md()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(SPACING.inline)
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(gpui_kit::rgb(palette.muted))
                        .child(if found.display {
                            crate::i18n::media::LATEX_MATH_DISPLAY_PREVIEW.get()
                        } else {
                            crate::i18n::media::LATEX_MATH_INLINE_PREVIEW.get()
                        }),
                )
                .when(is_stale, |row| {
                    row.child(
                        div()
                            .text_size(px(10.))
                            .text_color(gpui_kit::rgb(palette.muted))
                            .child("…"),
                    )
                }),
        )
        .child(body);

    Some(card.into_any_element())
}

fn paint_layout(layout: Arc<MathLayout>, scale: f32, alpha: f32) -> AnyElement {
    let width = (layout.width * scale).ceil().min(480.) + 6.;
    let height = (layout.height * scale).ceil().min(180.) + 6.;
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            layout.paint_with_alpha(bounds.origin, scale, alpha, window, cx);
        },
    )
    .w(px(width))
    .h(px(height))
    .into_any_element()
}
