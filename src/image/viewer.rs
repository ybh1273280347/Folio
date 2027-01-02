use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    Bounds, Context, CursorStyle, FocusHandle, Focusable, Image, ImageFormat, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Render, RenderImage, ScrollDelta,
    ScrollEvent, Window, assets::IconName, canvas,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
    },
    div, img, point,
    prelude::FluentBuilder, px, *,
};

use crate::{
    theme::color as rgb,
    ui::{FolioContextMenuExt, FolioTooltipExt as _, RADIUS, SPACING},
};
use super::viewport::{self, WHEEL_ZOOM_STEP, ZoomMode};

const MUTED: u32 = 0x787774;

const ZOOM_STEP: f32 = 1.2;
const LINE_SCROLL_PX: f32 = 36.0;
const FIT_PADDING: f32 = 48.0;

pub struct ImagePane {
    path: PathBuf,
    is_svg: bool,
    visible: bool,
    natural_size: Option<(f32, f32)>,
    raster_rendered: Option<Arc<RenderImage>>,
    raster_load: Task<()>,
    svg_tree: Option<Arc<usvg::Tree>>,
    svg_rendered: Option<(u32, Arc<RenderImage>)>,
    pending_drops: Vec<Arc<RenderImage>>,
    svg_rendering: bool,
    svg_failed_bucket: Option<u32>,
    has_complex_rich_text: bool,
    svg_complex_notice_dismissed: bool,
    load_error: Option<String>,
    zoom_mode: ZoomMode,
    pan: Point<Pixels>,
    viewport_bounds: Rc<Cell<Bounds<Pixels>>>,
    drag_state: Option<(Point<Pixels>, Point<Pixels>)>,
    ocr: Option<Entity<crate::ocr::OcrPopover>>,
    focus_handle: FocusHandle,
}

impl ImagePane {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut pane = Self {
            path,
            is_svg: false,
            visible: true,
            natural_size: None,
            raster_rendered: None,
            raster_load: Task::ready(()),
            svg_tree: None,
            svg_rendered: None,
            pending_drops: Vec::new(),
            svg_rendering: false,
            svg_failed_bucket: None,
            has_complex_rich_text: false,
            svg_complex_notice_dismissed: false,
            load_error: None,
            zoom_mode: ZoomMode::Fit,
            pan: Point::default(),
            viewport_bounds: Rc::new(Cell::new(Bounds::default())),
            drag_state: None,
            ocr: None,
            focus_handle: cx.focus_handle(),
        };
        pane.load_from_disk(cx);
        pane
    }

    pub fn file_path(&self) -> &Path {
        &self.path
    }

    pub fn set_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.path = path;
        self.reload(cx);
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.ocr = None;
        self.load_from_disk(cx);
        cx.notify();
    }

    fn start_ocr(
        &mut self,
        anchor: Point<Pixels>,
        task: Task<Result<String, String>>,
        cx: &mut Context<Self>,
    ) {
        let popover = cx.new(|cx| crate::ocr::OcrPopover::new_plain(anchor, task, cx));
        cx.subscribe(&popover, |this, _, event: &crate::ocr::OcrEvent, cx| {
            if matches!(event, crate::ocr::OcrEvent::Dismiss) {
                this.ocr = None;
                cx.notify();
            }
        })
        .detach();
        self.ocr = Some(popover);
        cx.notify();
    }

    pub fn set_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if !visible {
            self.raster_load = Task::ready(());
            if let Some((_, old)) = self.svg_rendered.take() {
                cx.drop_image(old, Some(window));
            }
            if let Some(old) = self.raster_rendered.take() {
                cx.drop_image(old, Some(window));
            }
            for old in self.pending_drops.drain(..) {
                cx.drop_image(old, Some(window));
            }
        } else if !self.is_svg
            && self.raster_rendered.is_none()
            && self.load_error.is_none()
        {
            self.load_from_disk(cx);
            cx.notify();
        }
    }

    pub fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, old)) = self.svg_rendered.take() {
            cx.drop_image(old, Some(window));
        }
        if let Some(old) = self.raster_rendered.take() {
            cx.drop_image(old, Some(window));
        }
        for old in self.pending_drops.drain(..) {
            cx.drop_image(old, Some(window));
        }
        self.raster_load = Task::ready(());
        self.svg_tree = None;
    }

    fn load_from_disk(&mut self, cx: &mut Context<Self>) {
        self.natural_size = None;
        self.raster_load = Task::ready(());
        if let Some(old) = self.raster_rendered.take() {
            self.pending_drops.push(old);
        }
        self.svg_tree = None;
        if let Some((_, old)) = self.svg_rendered.take() {
            self.pending_drops.push(old);
        }
        self.svg_failed_bucket = None;
        self.has_complex_rich_text = false;
        self.load_error = None;

        let ext = self
            .path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        self.is_svg = ext == "svg";

        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.load_error = Some(crate::i18n::media::img_load_failed(&err));
                return;
            }
        };

        if self.is_svg {
            let preprocessed = folio_svg::preprocess_svg_bytes(&bytes);
            self.has_complex_rich_text = preprocessed.has_complex_rich_text;
            let options = crate::svg::usvg_options();
            match usvg::Tree::from_data(&preprocessed.bytes, &options) {
                Ok(tree) => {
                    let size = tree.size();
                    self.natural_size = Some((size.width().max(1.0), size.height().max(1.0)));
                    self.svg_tree = Some(Arc::new(tree));
                }
                Err(err) => {
                    self.load_error = Some(crate::i18n::media::img_load_failed(&err));
                }
            }
            return;
        }

        let Some(format) = gpui_format_for_ext(&ext) else {
            self.load_error = Some(crate::i18n::media::img_load_failed(&format!(
                "Unsupported format: .{ext}"
            )));
            return;
        };

        if matches!(format, ImageFormat::Png | ImageFormat::Jpeg) {
            match decode_static_raster_bgra(&bytes) {
                Ok(buffer) => {
                    let (w, h) = buffer.dimensions();
                    self.natural_size = Some((w.max(1) as f32, h.max(1) as f32));
                    let image = RenderImage::new(vec![image::Frame::new(buffer)]);
                    self.raster_rendered = Some(Arc::new(image));
                }
                Err(err) => {
                    self.load_error = Some(crate::i18n::media::img_load_failed(&err));
                }
            }
            return;
        }

        // Own animation frames here so hiding a tab can release both the decoded
        // frames and its atlas tiles without changing GPUI's shared asset cache.
        let renderer = cx.svg_renderer();
        self.raster_load = cx.spawn(async move |pane, cx| {
            let image = cx
                .background_executor()
                .spawn(async move { Image::from_bytes(format, bytes).to_image_data(renderer) })
                .await;
            let _ = pane.update(cx, |pane, cx| {
                match image {
                    Ok(image) => {
                        let size = image.size(0);
                        pane.natural_size = Some((size.width.0 as f32, size.height.0 as f32));
                        pane.raster_rendered = Some(image);
                    }
                    Err(err) => {
                        pane.load_error = Some(crate::i18n::media::img_load_failed(&err));
                    }
                }
                cx.notify();
            });
        });
    }

    fn effective_scale(&self) -> f32 {
        self.zoom_mode.scale(|| self.natural_size.map_or(1.0, |size| {
            viewport::fit_scale(self.viewport_bounds.get(), size, FIT_PADDING, 32.0)
        }))
    }

    fn clamp_pan(&self, pan: Point<Pixels>, scale: f32) -> Point<Pixels> {
        let Some((nw, nh)) = self.natural_size else {
            return Point::default();
        };
        viewport::clamp_pan(self.viewport_bounds.get(), pan, nw * scale, nh * scale)
    }

    fn zoom_to_at(&mut self, new_scale: f32, anchor: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let old_scale = self.effective_scale();
        if let Some((scale, pan)) = self.zoom_mode.zoom_to(
            old_scale, new_scale, self.pan, anchor, self.viewport_bounds.get(),
        ) {
            self.pan = self.clamp_pan(pan, scale);
            cx.notify();
        }
    }

    fn zoom_by(&mut self, factor: f32, anchor: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let next = self.effective_scale() * factor;
        self.zoom_to_at(next, anchor, cx);
    }

    fn reset_fit(&mut self, cx: &mut Context<Self>) {
        self.zoom_mode = ZoomMode::Fit;
        self.pan = Point::default();
        cx.notify();
    }

    fn set_actual_size(&mut self, anchor: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if anchor.is_some() {
            self.zoom_to_at(1.0, anchor, cx);
        } else {
            self.zoom_mode = ZoomMode::Custom(1.0);
            self.pan = Point::default();
            cx.notify();
        }
    }

    fn ensure_svg_rendered(&mut self, display_scale: f32, cx: &mut Context<Self>) {
        let Some(tree) = self.svg_tree.clone() else {
            return;
        };
        let max_density = folio_svg::bounded_raster_density(&tree, 8.0, crate::svg::PREVIEW_LIMIT);
        // Quantize density to 0.25 steps so smooth wheel zooming stays responsive and cache-friendly.
        let target_density = ((display_scale.max(0.25) * 4.0).ceil() / 4.0).min(max_density);
        let bucket = (target_density * 100.0).round() as u32;

        if self.svg_rendered.as_ref().is_some_and(|(b, _)| *b == bucket)
            || self.svg_rendering
            || self.svg_failed_bucket == Some(bucket)
        {
            return;
        }
        // Let one job finish before sampling the latest zoom. Reloads and hiding
        // a tab can invalidate the result, but do not free its worker budget early.
        self.svg_rendering = true;
        cx.spawn(async move |pane, cx| {
            let source = tree.clone();
            let rendered = cx
                .background_executor()
                .spawn(async move { crate::svg::rasterize_tree(&tree, target_density) })
                .await;
            let _ = pane.update(cx, |pane, cx| {
                pane.svg_rendering = false;
                if !pane.visible {
                    return;
                }
                cx.notify();
                if !pane.svg_tree.as_ref().is_some_and(|current| Arc::ptr_eq(current, &source)) {
                    return;
                }
                match rendered {
                    Some(image) => {
                        if let Some((_, old)) = pane.svg_rendered.replace((bucket, image)) {
                            pane.pending_drops.push(old);
                        }
                        pane.load_error = None;
                    }
                    None => {
                        pane.svg_failed_bucket = Some(bucket);
                        if pane.svg_rendered.is_none() {
                            pane.load_error = Some("Failed to allocate SVG bitmap".to_owned());
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn handle_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        if self.natural_size.is_none() {
            return;
        }
        let (dx, dy) = match event.delta {
            ScrollDelta::Pixels(delta) => (f32::from(delta.x), f32::from(delta.y)),
            ScrollDelta::Lines(lines) => (lines.x * LINE_SCROLL_PX, lines.y * LINE_SCROLL_PX),
        };
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        cx.stop_propagation();
        if event.modifiers.control || event.modifiers.platform {
            let steps = match event.delta {
                ScrollDelta::Pixels(delta) => f32::from(delta.y) / 40.0,
                ScrollDelta::Lines(lines) => lines.y,
            };
            if steps != 0.0 {
                let factor = WHEEL_ZOOM_STEP.powf(steps);
                self.zoom_by(factor, Some(event.position), cx);
            }
            return;
        }

        let scale = self.effective_scale();
        let next_pan = point(self.pan.x + px(dx), self.pan.y + px(dy));
        self.pan = self.clamp_pan(next_pan, scale);
        cx.notify();
    }

    fn handle_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.ocr.as_ref().is_some_and(|ocr| ocr.read(cx).is_hovered()) {
            return;
        }
        if self.ocr.take().is_some() {
            cx.notify();
            return;
        }
        self.focus_handle.focus(window, cx);
        if self.natural_size.is_none() {
            return;
        }
        if event.click_count >= 2 {
            match self.zoom_mode {
                ZoomMode::Fit => self.set_actual_size(Some(event.position), cx),
                ZoomMode::Custom(_) => self.reset_fit(cx),
            }
            return;
        }
        self.drag_state = Some((event.position, self.pan));
        cx.notify();
    }

    fn handle_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((start_pos, start_pan)) = self.drag_state else {
            return;
        };
        if !event.dragging() {
            self.drag_state = None;
            cx.notify();
            return;
        }
        let scale = self.effective_scale();
        let next_pan = point(
            start_pan.x + (event.position.x - start_pos.x),
            start_pan.y + (event.position.y - start_pos.y),
        );
        self.pan = self.clamp_pan(next_pan, scale);
        cx.notify();
    }

    fn handle_mouse_up(&mut self, cx: &mut Context<Self>) {
        if self.drag_state.take().is_some() {
            cx.notify();
        }
    }

    fn handle_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && self.ocr.take().is_some() {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if !(event.keystroke.modifiers.control || event.keystroke.modifiers.platform) {
            return;
        }
        match event.keystroke.key.as_str() {
            "=" | "+" => {
                self.zoom_by(ZOOM_STEP, None, cx);
                cx.stop_propagation();
            }
            "-" | "_" => {
                self.zoom_by(1.0 / ZOOM_STEP, None, cx);
                cx.stop_propagation();
            }
            "0" => {
                self.reset_fit(cx);
                cx.stop_propagation();
            }
            "1" => {
                self.set_actual_size(None, cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }
}

impl Focusable for ImagePane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ImagePane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.pending_drops.drain(..) {
            cx.drop_image(old, Some(window));
        }
        let scale = self.effective_scale();
        let clamped_pan = self.clamp_pan(self.pan, scale);
        if clamped_pan != self.pan {
            self.pan = clamped_pan;
        }
        if self.is_svg {
            self.ensure_svg_rendered(scale * window.scale_factor(), cx);
        }

        let bounds_cell = self.viewport_bounds.clone();
        let dragging = self.drag_state.is_some();
        let percent = (scale * 100.0).round() as u32;
        let is_fit = matches!(self.zoom_mode, ZoomMode::Fit);
        let is_actual = !is_fit && percent == 100;
        let palette = crate::theme::palette();

        let mut stage = div()
            .id("image-viewer-stage")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(0xf5f5f4))
            .key_context("FolioImageViewer")
            .track_focus(&self.focus_handle)
            .cursor(if dragging {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_scroll(cx.listener(|pane, event: &ScrollEvent, _, cx| {
                pane.handle_scroll(event, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|pane, event: &MouseDownEvent, window, cx| {
                    pane.handle_mouse_down(event, window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|pane, event: &MouseMoveEvent, _, cx| {
                pane.handle_mouse_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|pane, _, _, cx| {
                    pane.handle_mouse_up(cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|pane, _, _, cx| {
                    pane.handle_mouse_up(cx);
                }),
            )
            .on_key_down(cx.listener(|pane, event: &KeyDownEvent, _, cx| {
                pane.handle_key_down(event, cx);
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_cell.set(bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );

        if let Some(error) = &self.load_error {
            stage = stage.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(SPACING.group)
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(error.clone()),
            );
        } else if let Some((nw, nh)) = self.natural_size {
            let bounds = self.viewport_bounds.get();
            let vw = f32::from(bounds.size.width);
            let vh = f32::from(bounds.size.height);
            let drawn_w = nw * scale;
            let drawn_h = nh * scale;
            let left = (vw - drawn_w) * 0.5 + f32::from(self.pan.x);
            let top = (vh - drawn_h) * 0.5 + f32::from(self.pan.y);

            let image_el = if self.is_svg {
                self.svg_rendered.as_ref().map(|(_, rendered)| {
                    img(rendered.clone())
                        .w(px(drawn_w))
                        .h(px(drawn_h))
                        .object_fit(ObjectFit::Fill)
                        .into_any_element()
                })
            } else {
                self.raster_rendered.as_ref().map(|rendered| {
                    img(rendered.clone())
                        .w(px(drawn_w))
                        .h(px(drawn_h))
                        .object_fit(ObjectFit::Fill)
                        .into_any_element()
                })
            };

            if let Some(image_el) = image_el {
                stage = stage.child(
                    div()
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(drawn_w))
                        .h(px(drawn_h))
                        .when(self.is_svg, |box_div| {
                            // Draw a crisp paper surface behind transparent SVGs so dark strokes stay legible.
                            box_div.bg(rgb(0xffffff)).shadow_sm()
                        })
                        .child(image_el),
                );
            }
        }

        if self.load_error.is_none() {
            let hud = div()
                .id("image-viewer-hud")
                .absolute()
                .bottom(SPACING.inset)
                .right(SPACING.inset)
                .h(px(28.))
                .px(SPACING.inset_compact)
                .rounded(RADIUS.control)
                .bg(gpui_kit::rgb(palette.surface))
                .border_1()
                .border_color(gpui_kit::rgb(palette.border))
                .shadow_md()
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .cursor_default()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(crate::ui::with_folio_tooltip(
                    "image-zoom-out-tip",
                    "image-zoom",
                    crate::i18n::media::IMG_TOOLTIP_ZOOM_OUT,
                    Button::new("image-zoom-out")
                        .ghost()
                        .compact()
                        .with_size(px(14.))
                        .h(px(22.))
                        .w(px(22.))
                        .rounded(RADIUS.chip)
                        .icon(crate::ui::icon(IconName::Minus))
                        .accessibility_label(crate::i18n::media::IMG_TOOLTIP_ZOOM_OUT)
                        .on_click(cx.listener(|pane, _, _, cx| {
                            pane.zoom_by(1.0 / ZOOM_STEP, None, cx);
                        })),
                ))
                .child(
                    div()
                        .id("image-zoom-fit")
                        .px(SPACING.inset_compact)
                        .h(px(22.))
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(gpui_kit::rgb(palette.muted))
                        .hover(|s| s.bg(gpui_kit::rgb(palette.hover)))
                        .folio_tooltip("image-zoom", crate::i18n::media::IMG_TOOLTIP_FIT.get())
                        .on_click(cx.listener(|pane, _, _, cx| {
                            pane.reset_fit(cx);
                        }))
                        .child(format!("{percent}%")),
                )
                .child(crate::ui::with_folio_tooltip(
                    "image-zoom-in-tip",
                    "image-zoom",
                    crate::i18n::media::IMG_TOOLTIP_ZOOM_IN,
                    Button::new("image-zoom-in")
                        .ghost()
                        .compact()
                        .with_size(px(14.))
                        .h(px(22.))
                        .w(px(22.))
                        .rounded(RADIUS.chip)
                        .icon(crate::ui::icon(IconName::Plus))
                        .accessibility_label(crate::i18n::media::IMG_TOOLTIP_ZOOM_IN)
                        .on_click(cx.listener(|pane, _, _, cx| {
                            pane.zoom_by(ZOOM_STEP, None, cx);
                        })),
                ))
                .child(div().w(px(1.)).h(px(14.)).bg(gpui_kit::rgb(palette.divider)))
                .child(
                    div()
                        .id("image-zoom-actual")
                        .px(SPACING.inset_compact)
                        .h(px(22.))
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .text_xs()
                        .when(is_actual, |btn| {
                            btn.cursor_default()
                                .text_color(gpui_kit::rgb(palette.muted))
                                .opacity(0.5)
                        })
                        .when(!is_actual, |btn| {
                            btn.cursor_pointer()
                                .text_color(gpui_kit::rgb(palette.text))
                                .hover(|s| s.bg(gpui_kit::rgb(palette.hover)))
                                .on_click(cx.listener(|pane, _, _, cx| {
                                    pane.set_actual_size(None, cx);
                                }))
                        })
                        .folio_tooltip("image-zoom", crate::i18n::media::IMG_TOOLTIP_ACTUAL.get())
                        .child(crate::i18n::media::IMG_ACTUAL_SIZE.get()),
                );

            stage = stage.child(hud);

            if self.has_complex_rich_text && !self.svg_complex_notice_dismissed {
                let notice = div()
                    .id("image-svg-complex-notice")
                    .absolute()
                    .top(SPACING.inset)
                    .left(SPACING.inset_surface)
                    .right(SPACING.inset_surface)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .px(SPACING.inset)
                    .py(SPACING.stack_tight)
                    .rounded(RADIUS.card)
                    .bg(rgb(0xfffbeb).opacity(0.95))
                    .border_1()
                    .border_color(rgb(0xfde68a))
                    .text_xs()
                    .text_color(rgb(0x92400e))
                    .cursor_default()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(crate::i18n::media::IMG_SVG_COMPLEX_NOTICE.get()),
                    )
                    .child(
                        crate::ui::control("dismiss-svg-complex-notice", IconName::Close)
                            .on_click(cx.listener(|pane, _, _, cx| {
                                pane.svg_complex_notice_dismissed = true;
                                cx.notify();
                            })),
                    );
                stage = stage.child(notice);
            }
        }

        stage = stage.children(self.ocr.clone());

        let path = self.path.clone();
        let weak = cx.entity().downgrade();
        stage
            .folio_context_menu(move |menu, _, _| {
                let source = super::clipboard::CopyImage::File(path.clone());
                let weak = weak.clone();
                menu.item(source.clone().menu_item())
                    .item(source.ocr_menu_item(move |anchor, task, _, cx| {
                        let _ = weak.update(cx, |pane, cx| pane.start_ocr(anchor, task, cx));
                    }))
            })
            .into_any_element()
    }
}

fn gpui_format_for_ext(ext: &str) -> Option<ImageFormat> {
    match ext {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::Webp),
        "gif" => Some(ImageFormat::Gif),
        _ => None,
    }
}

pub(super) fn decode_static_raster_bgra(bytes: &[u8]) -> Result<image::RgbaImage, String> {
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| err.to_string())?
        .into_decoder()
        .map_err(|err| err.to_string())?;
    let orientation = image::ImageDecoder::orientation(&mut decoder).map_err(|err| err.to_string())?;
    let mut decoded = image::DynamicImage::from_decoder(decoder).map_err(|err| err.to_string())?;
    decoded.apply_orientation(orientation);
    let mut rgba = decoded.into_rgba8();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Ok(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[::core::prelude::v1::test]
    fn rehydratable_render_image_and_static_bgra_decode_roundtrip() {
        // Verify static PNG decode swaps RGBA -> BGRA cleanly in a single pass.
        let src = image::RgbaImage::from_pixel(2, 1, image::Rgba([0x11, 0x22, 0x33, 0xff]));
        let mut encoded = Vec::new();
        image::DynamicImage::ImageRgba8(src)
            .write_to(&mut std::io::Cursor::new(&mut encoded), image::ImageFormat::Png)
            .expect("encode png");
        let decoded = decode_static_raster_bgra(&encoded).expect("decode static png");
        let (w, h) = decoded.dimensions();
        let ordinary = RenderImage::new(vec![image::Frame::new(decoded.clone())]);
        let bgra = decoded.into_raw();
        assert_eq!((w, h), (2, 1));
        assert_eq!(bgra, vec![0x33, 0x22, 0x11, 0xff, 0x33, 0x22, 0x11, 0xff]);

        // Verify RenderImage::new_rehydratable exposes metadata & copy_bytes without invoking rebuild prematurely.
        let rebuilds = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&rebuilds);
        let expected = bgra.clone();
        let image = RenderImage::new_rehydratable(w, h, bgra, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            Some(vec![0x33, 0x22, 0x11, 0xff, 0x33, 0x22, 0x11, 0xff])
        });
        assert_eq!(image.frame_count(), 1);
        assert_ne!(ordinary.id, image.id);
        assert_eq!(image.size(0), gpui_kit::size(gpui_kit::DevicePixels(2), gpui_kit::DevicePixels(1)));
        assert_eq!(image.copy_bytes(0).as_deref(), Some(expected.as_slice()));
        assert_eq!(rebuilds.load(Ordering::Relaxed), 0);
    }
}
