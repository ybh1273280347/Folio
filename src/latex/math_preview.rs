//! Native `latex-rust` math hover popover (Folio popover spec: `popover_card` + `popover_enter`)
//! and Markdown-style Formula Editor Modal (opened by double-clicking a math formula in `.tex`).

use super::{LatexFormulaEditorState, MathHoverState};
use crate::math::{MathPreview, MathRenderer};
use crate::math_layout::MathLayout;
use crate::ui::{PopoverDirection, RADIUS, SPACING, popover_card, popover_enter};
use folio_latex_core::editing;
use folio_latex_core::index::MacroDef;
use gpui_kit::{component::input::Editor, *};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// Render Folio's native hover popover above/below the hovered LaTeX formula.
/// Triggered only by mouse hover over a math region (never disturbs keyboard cursor navigation).
pub(crate) fn render_hover_math_popover(
    hover: &MathHoverState,
    math: &Entity<MathRenderer>,
    macros: &[MacroDef],
    last_good: &Rc<RefCell<Option<Arc<MathLayout>>>>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let expanded = editing::expand_macros(&hover.latex, macros);
    let renderer = math.read(cx);
    let scale = renderer.preview_scale(hover.display);
    let preview = {
        let mut guard = last_good.borrow_mut();
        renderer.preview(&expanded, hover.display, &mut guard)
    };

    let (body, width, height) = match preview {
        MathPreview::Ready(layout) => paint_layout_sized(layout, scale, 1.0, 480., 180.),
        MathPreview::Stale(layout) => paint_layout_sized(layout, scale, 0.45, 480., 180.),
        MathPreview::Empty | MathPreview::Pending | MathPreview::Failed => return None,
    };

    let palette = crate::theme::palette();
    let card_w = (width + 28.0).clamp(160.0, 520.0);
    let card_h = height + 44.0;
    let vp = window.viewport_size();
    let vp_w = f32::from(vp.width);
    let vp_h = f32::from(vp.height);

    let anchor_x = f32::from(hover.anchor.x);
    let anchor_y = f32::from(hover.anchor.y);
    let left = (anchor_x - card_w * 0.5).clamp(12.0, (vp_w - card_w - 12.0).max(12.0));
    let show_above = anchor_y - card_h - 14.0 >= 44.0;
    let (top, direction) = if show_above {
        (anchor_y - card_h - 14.0, PopoverDirection::Up)
    } else {
        ((anchor_y + 22.0).min((vp_h - card_h - 12.0).max(44.0)), PopoverDirection::Down)
    };

    let card = popover_card("latex-math-hover-card")
        .px(SPACING.inset)
        .py(SPACING.stack_tight)
        .max_w(px(520.))
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .child(body),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .text_size(px(10.5))
                .text_color(gpui_kit::rgb(palette.muted))
                .child(crate::i18n::media::LATEX_MATH_HOVER_HINT.get()),
        );

    let animated = popover_enter(
        card,
        ("latex-math-hover-enter", hover.seq),
        direction,
    );

    Some(
        deferred(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .child(animated),
        )
        .with_priority(2)
        .into_any_element(),
    )
}

/// Render the Markdown-identical Formula Editor Modal (`crate::ui::modal_overlay`)
/// for editing a double-clicked `.tex` formula with live macro-expanded native preview.
pub(crate) fn render_formula_editor_modal(
    session: &LatexFormulaEditorState,
    math: &Entity<MathRenderer>,
    macros: &[MacroDef],
    on_apply: Rc<dyn Fn(&mut Window, &mut App)>,
    on_cancel: Rc<dyn Fn(&mut Window, &mut App)>,
    cx: &App,
) -> AnyElement {
    let raw_now = session.editor.read(cx).value().to_string();
    let cleaned = strip_labels_for_preview(&raw_now);
    let expanded = editing::expand_macros(&cleaned, macros);

    let renderer = math.read(cx);
    let scale = renderer.preview_scale(session.display);
    let preview = {
        let mut guard = session.last_good.borrow_mut();
        renderer.preview(&expanded, session.display, &mut guard)
    };

    let palette = crate::theme::palette();
    let preview_bg = gpui_kit::rgb(palette.background);
    let preview_border = palette.card_border();
    let (preview_body, is_stale) = match preview {
        MathPreview::Ready(layout) => (
            Some(paint_layout_sized(layout, scale, 1.0, 520., 160.).0),
            false,
        ),
        MathPreview::Stale(layout) => (
            Some(paint_layout_sized(layout, scale, 0.42, 520., 160.).0),
            true,
        ),
        MathPreview::Empty | MathPreview::Pending | MathPreview::Failed => (None, false),
    };

    let cancel_esc = on_cancel.clone();
    let cancel_key = on_cancel.clone();
    let apply_key = on_apply.clone();
    let apply_enter = on_apply.clone();
    let cancel_btn = on_cancel.clone();
    let apply_btn = on_apply.clone();

    crate::ui::modal_overlay(
        crate::i18n::media::LATEX_MATH_EDIT_TITLE.get(),
        None,
        div()
            .flex()
            .flex_col()
            .gap(SPACING.stack)
            .capture_action(move |_: &gpui_kit::base::input::Escape, window, cx| {
                cancel_esc(window, cx);
                cx.stop_propagation();
            })
            .capture_action(move |action: &gpui_kit::base::input::Enter, window, cx| {
                if action.secondary {
                    apply_enter(window, cx);
                    cx.stop_propagation();
                }
            })
            .capture_key_down(move |ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    cancel_key(window, cx);
                    cx.stop_propagation();
                } else if ev.keystroke.key == "enter"
                    && (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform)
                {
                    apply_key(window, cx);
                    cx.stop_propagation();
                }
            })
            .child(
                div()
                    .w_full()
                    .min_h(px(96.))
                    .px(SPACING.inset_surface)
                    .py(SPACING.inset_surface)
                    .rounded(RADIUS.card)
                    .bg(preview_bg)
                    .border_1()
                    .border_color(if is_stale {
                        preview_border
                    } else {
                        palette.accent_alpha(0.28)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .children(preview_body),
            )
            .child(
                div().h(px(140.)).w_full().child(
                    Editor::new(&session.editor)
                        .appearance(false)
                        .bordered(true)
                        .size_full()
                        .font_family("Consolas")
                        .text_size(px(16.)),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(SPACING.inline)
                    .child(
                        crate::ui::button_secondary(
                            "cancel-latex-formula",
                            crate::i18n::common::CANCEL.get(),
                        )
                        .on_click(move |_, window, cx| cancel_btn(window, cx)),
                    )
                    .child(
                        crate::ui::button_primary(
                            "apply-latex-formula",
                            crate::i18n::common::APPLY.get(),
                        )
                        .on_click(move |_, window, cx| apply_btn(window, cx)),
                    ),
            ),
    )
    .into_any_element()
}

fn paint_layout_sized(
    layout: Arc<MathLayout>,
    scale: f32,
    alpha: f32,
    max_w: f32,
    max_h: f32,
) -> (AnyElement, f32, f32) {
    let width = (layout.width * scale).ceil().min(max_w) + 6.;
    let height = (layout.height * scale).ceil().min(max_h) + 6.;
    let el = canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            layout.paint_with_alpha(bounds.origin, scale, alpha, window, cx);
        },
    )
    .w(px(width))
    .h(px(height))
    .into_any_element();
    (el, width, height)
}

fn strip_labels_for_preview(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(idx) = rest.find("\\label{") {
        out.push_str(&rest[..idx]);
        if let Some(end) = rest[idx + 7..].find('}') {
            rest = &rest[idx + 7 + end + 1..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}
