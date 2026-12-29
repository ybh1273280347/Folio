//! Compact Ctrl+hover preview cards (native `latex-rust` math + image/PDF figure thumbnails)
//! and Markdown-style Formula Editor Modal (opened by double-clicking a math formula in `.tex`).

use super::{
    HoverPreviewContent, ImageThumbSlot, LatexFormulaEditorState, LatexHoverPreview,
};
use crate::math::{MathPreview, MathRenderer};
use crate::math::layout::MathLayout;
use crate::ui::{PopoverDirection, RADIUS, SPACING, popover_enter};
use folio_latex_core::editing;
use folio_latex_core::index::MacroDef;
use gpui_kit::{component::input::Editor, *};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// Decode a raster image (`.png`/`.jpg`/`.webp`/`.gif`/`.bmp`), `.svg`, or `.pdf` (page 1)
/// into a compact BGRA `RenderImage` suitable for Ctrl+hover thumbnail preview.
pub(crate) fn decode_thumbnail_blocking(path: &Path) -> Option<(Arc<RenderImage>, u32, u32)> {
    const MAX_W: u32 = 520;
    const MAX_H: u32 = 360;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())?;

    if ext == "pdf" {
        let bytes = Arc::new(std::fs::read(path).ok()?);
        let doc = folio_pdf::parse(bytes).ok()?;
        let dims = folio_pdf::page_dims(&doc);
        let (pw, ph) = *dims.first()?;
        let scale = (MAX_W as f32 / pw.max(1.0))
            .min(MAX_H as f32 / ph.max(1.0))
            .clamp(0.25, 2.0);
        let (w, h, bgra) = folio_pdf::rasterize_page_bgra(&doc, 0, scale).ok()?;
        let buf = image::RgbaImage::from_raw(w, h, bgra)?;
        let img = Arc::new(RenderImage::new(vec![image::Frame::new(buf)]));
        return Some((img, w, h));
    }

    if ext == "svg" {
        let data = std::fs::read(path).ok()?;
        let opt = usvg::Options::default();
        let tree = usvg::Tree::from_data(&data, &opt).ok()?;
        let sz = tree.size();
        let scale = (MAX_W as f32 / sz.width().max(1.0))
            .min(MAX_H as f32 / sz.height().max(1.0))
            .clamp(0.25, 2.0);
        let pixmap = folio_svg::rasterize_pixmap(&tree, scale, f32::INFINITY)?;
        let (w, h) = (pixmap.width(), pixmap.height());
        let buf = image::RgbaImage::from_raw(w, h, folio_svg::into_bgra(pixmap))?;
        let img = Arc::new(RenderImage::new(vec![image::Frame::new(buf)]));
        return Some((img, w, h));
    }

    let dyn_img = image::open(path).ok()?;
    let thumb = dyn_img.thumbnail(MAX_W, MAX_H).to_rgba8();
    let (w, h) = thumb.dimensions();
    let mut raw = thumb.into_raw();
    for px in raw.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let buf = image::RgbaImage::from_raw(w, h, raw)?;
    let img = Arc::new(RenderImage::new(vec![image::Frame::new(buf)]));
    Some((img, w, h))
}

/// Render a lightweight, compact Ctrl+hover preview directly above or below the hovered
/// formula or figure reference in window coordinates (mounted at Workspace root).
pub(crate) fn render_hover_preview(
    hover: &LatexHoverPreview,
    math: &Entity<MathRenderer>,
    macros: &[MacroDef],
    index_version: u64,
    last_good: &Rc<RefCell<Option<Arc<MathLayout>>>>,
    thumbs: &HashMap<PathBuf, ImageThumbSlot>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let palette = crate::theme::palette();

    let (body, content_w, content_h) = match &hover.content {
        HoverPreviewContent::Math {
            latex,
            expanded_latex,
            index_version: cached_ver,
            display,
        } => {
            let expanded_cow = if *cached_ver == index_version {
                std::borrow::Cow::Borrowed(expanded_latex.as_str())
            } else {
                std::borrow::Cow::Owned(editing::expand_macros(latex, macros))
            };
            let renderer = math.read(cx);
            let scale = (renderer.preview_scale(*display) * 0.86).max(0.82);
            let preview = {
                let mut guard = last_good.borrow_mut();
                renderer.preview(&expanded_cow, *display, &mut guard)
            };
            match preview {
                MathPreview::Ready(layout) => paint_layout_sized(layout, scale, 1.0, 440., 150.),
                MathPreview::Stale(layout) => paint_layout_sized(layout, scale, 0.45, 440., 150.),
                MathPreview::Empty | MathPreview::Pending | MathPreview::Failed => return None,
            }
        }
        HoverPreviewContent::Image { abs_path, rel_label } => {
            let ImageThumbSlot::Ready { image, width, height } = thumbs.get(abs_path)? else {
                return None;
            };
            let nat_w = (*width).max(1) as f32;
            let nat_h = (*height).max(1) as f32;
            let scale = (260.0 / nat_w).min(180.0 / nat_h).min(1.0);
            let disp_w = (nat_w * scale).round().max(36.0);
            let disp_h = (nat_h * scale).round().max(24.0);
            let el = div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .child(
                    img(image.clone())
                        .w(px(disp_w))
                        .h(px(disp_h))
                        .rounded(px(4.)),
                )
                .child(
                    div()
                        .max_w(px(disp_w.max(120.0)))
                        .text_size(px(10.5))
                        .text_color(gpui_kit::rgb(palette.muted))
                        .truncate()
                        .child(rel_label.clone()),
                )
                .into_any_element();
            (el, disp_w.max(120.0), disp_h + 18.0)
        }
    };

    // Compact lightweight surface: thin subtle border + light shadow, zero modal heaviness.
    let pad_x = 10.0_f32;
    let pad_y = 6.0_f32;
    let card_w = (content_w + pad_x * 2.0).clamp(64.0, 468.0);
    let card_h = content_h + pad_y * 2.0;
    let vp = window.viewport_size();
    let vp_w = f32::from(vp.width);
    let vp_h = f32::from(vp.height);

    let anchor_x = f32::from(hover.anchor.x);
    let anchor_y = f32::from(hover.anchor.y);
    let left = (anchor_x - card_w * 0.5).clamp(10.0, (vp_w - card_w - 10.0).max(10.0));
    let above_y = anchor_y - card_h - 14.0;
    let below_y = anchor_y + 20.0;
    let (top, direction) = if above_y >= 44.0 {
        (above_y, PopoverDirection::Up)
    } else if below_y + card_h <= vp_h - 10.0 {
        (below_y, PopoverDirection::Down)
    } else if above_y >= (vp_h - (below_y + card_h)) {
        (above_y.max(44.0), PopoverDirection::Up)
    } else {
        (
            below_y.min((vp_h - card_h - 10.0).max(44.0)),
            PopoverDirection::Down,
        )
    };

    let card = div()
        .id("latex-ctrl-hover-preview")
        .px(px(pad_x))
        .py(px(pad_y))
        .rounded(px(8.))
        .bg(palette.elevated_surface())
        .border_1()
        .border_color(palette.subtle_border())
        .shadow_sm()
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .child(body);

    let animated = popover_enter(card, ("latex-ctrl-hover-enter", hover.seq), direction);

    Some(
        deferred(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .child(animated),
        )
        .with_priority(15)
        .into_any_element(),
    )
}

/// Render the Markdown-identical Formula Editor Modal (`crate::ui::modal_overlay`)
/// for editing a double-clicked `.tex` formula with live macro-expanded native preview.
pub(crate) fn render_formula_editor_modal(
    session: &LatexFormulaEditorState,
    math: &Entity<MathRenderer>,
    macros: &[MacroDef],
    index_version: u64,
    editor_font_family: String,
    editor_font_size: f32,
    on_apply: Rc<dyn Fn(&mut Window, &mut App)>,
    on_cancel: Rc<dyn Fn(&mut Window, &mut App)>,
    cx: &App,
) -> AnyElement {
    let raw_now = session.editor.read(cx).value().to_string();
    let expanded = {
        let mut cache = session.expanded_cache.borrow_mut();
        if let Some((cached_raw, cached_ver, cached_exp)) = cache.as_ref()
            && *cached_ver == index_version
            && *cached_raw == raw_now
        {
            cached_exp.clone()
        } else {
            let cleaned = strip_labels_for_preview(&raw_now);
            let exp = editing::expand_macros(&cleaned, macros);
            *cache = Some((raw_now, index_version, exp.clone()));
            exp
        }
    };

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
                        .font_family(editor_font_family)
                        .text_size(px(editor_font_size)),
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
    let width = (layout.width * scale).ceil().min(max_w) + 4.;
    let height = (layout.height * scale).ceil().min(max_h) + 4.;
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
