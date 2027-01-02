use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    Bounds, Context, CursorStyle, EventEmitter, FocusHandle, Focusable, Image, ImageFormat,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Render, RenderImage,
    ScrollDelta, ScrollEvent, SvgRenderer, Window,
    assets::IconName,
    canvas,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
    },
    div, img, point,
    prelude::FluentBuilder,
    px, *,
};

use crate::ui::FolioTooltipExt as _;

use super::{
    clipboard::{extract_svg_text, resolve_markdown_image_path},
    viewer::decode_static_raster_bgra,
    viewport::{self, WHEEL_ZOOM_STEP, ZoomMode},
};
use crate::ui::{FolioContextMenuExt, RADIUS, SPACING};
use super::clipboard::CopyImage;

const ZOOM_STEP: f32 = 1.25;
const FIT_PADDING: f32 = 96.0;
const MERMAID_CARD_PADDING: f32 = 24.0;
const SVG_CARD_PADDING: f32 = 16.0;
const MAX_REMOTE_IMAGE_BYTES: usize = 32 * 1024 * 1024;

pub struct LightboxClose;

#[derive(Clone, Copy)]
enum SvgSurface {
    /// Theme-aware Mermaid diagram rendered on `palette.surface`.
    MermaidCard,
    /// Standalone `.svg` Markdown image rendered on white paper so dark strokes stay legible.
    PaperCard,
}

enum LightboxContent {
    Loading {
        load_task: Option<Task<()>>,
    },
    Error(String),
    Svg {
        tree: Arc<usvg::Tree>,
        initial_image: Option<Arc<RenderImage>>,
        rendered: Option<Arc<RenderImage>>,
        requested_density: Option<f32>,
        raster_task: Option<Task<()>>,
        surface: SvgSurface,
    },
    Raster {
        image: Arc<RenderImage>,
        natural_size: (f32, f32),
    },
}

pub(super) enum DecodedLightboxImage {
    Svg(Arc<usvg::Tree>),
    Raster {
        image: Arc<RenderImage>,
        natural_size: (f32, f32),
    },
}

pub struct ImageLightbox {
    content: LightboxContent,
    zoom_mode: ZoomMode,
    pan: Point<Pixels>,
    viewport_bounds: Rc<Cell<Bounds<Pixels>>>,
    drag_state: Option<(Point<Pixels>, Point<Pixels>)>,
    ocr: Option<Entity<crate::ocr::OcrPopover>>,
    focus_handle: FocusHandle,
    previous_focus: Option<WeakFocusHandle>,
}

impl EventEmitter<LightboxClose> for ImageLightbox {}

impl ImageLightbox {
    pub fn new_svg(
        svg_tree: Arc<usvg::Tree>,
        initial_image: Arc<RenderImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_content(
            LightboxContent::Svg {
                tree: svg_tree,
                initial_image: Some(initial_image),
                rendered: None,
                requested_density: None,
                raster_task: None,
                surface: SvgSurface::MermaidCard,
            },
            window,
            cx,
        )
    }

    pub fn new_markdown_image(
        doc_dir: PathBuf,
        uri: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let svg_renderer = cx.svg_renderer();
        let load_task = cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load_markdown_image(&doc_dir, &uri, svg_renderer) })
                .await;
            let _ = view.update_in(cx, |view, _, cx| {
                match result {
                    Ok(DecodedLightboxImage::Svg(tree)) => {
                        view.content = LightboxContent::Svg {
                            tree,
                            initial_image: None,
                            rendered: None,
                            requested_density: None,
                            raster_task: None,
                            surface: SvgSurface::PaperCard,
                        };
                    }
                    Ok(DecodedLightboxImage::Raster {
                        image,
                        natural_size,
                    }) => {
                        view.content = LightboxContent::Raster {
                            image,
                            natural_size,
                        };
                    }
                    Err(err) => {
                        view.content = LightboxContent::Error(err);
                    }
                }
                cx.notify();
            });
        });

        Self::with_content(
            LightboxContent::Loading {
                load_task: Some(load_task),
            },
            window,
            cx,
        )
    }

    fn with_content(content: LightboxContent, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let previous_focus = window.focused(cx).map(|focus| focus.downgrade());
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        Self {
            content,
            zoom_mode: ZoomMode::Fit,
            pan: Point::default(),
            viewport_bounds: Rc::new(Cell::new(Bounds {
                origin: Point::default(),
                size: window.viewport_size(),
            })),
            drag_state: None,
            ocr: None,
            focus_handle,
            previous_focus,
        }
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

    pub(crate) fn release(&mut self, window: &mut Window, cx: &mut App) {
        match std::mem::replace(&mut self.content, LightboxContent::Error(String::new())) {
            LightboxContent::Loading { mut load_task } => {
                load_task.take();
            }
            LightboxContent::Svg {
                rendered,
                mut raster_task,
                ..
            } => {
                raster_task.take();
                if let Some(image) = rendered {
                    cx.drop_image(image, Some(window));
                }
            }
            LightboxContent::Raster { image, .. } => {
                cx.drop_image(image, Some(window));
            }
            LightboxContent::Error(_) => {}
        }
        if let Some(focus) = self.previous_focus.as_ref().and_then(WeakFocusHandle::upgrade) {
            focus.focus(window, cx);
        }
    }

    fn natural_size(&self) -> Option<(f32, f32)> {
        match &self.content {
            LightboxContent::Svg { tree, .. } => {
                let size = tree.size();
                Some((size.width().max(1.0), size.height().max(1.0)))
            }
            LightboxContent::Raster { natural_size, .. } => Some(*natural_size),
            LightboxContent::Loading { .. } | LightboxContent::Error(_) => None,
        }
    }

    fn card_padding(&self) -> f32 {
        match &self.content {
            LightboxContent::Svg {
                surface: SvgSurface::MermaidCard,
                ..
            } => MERMAID_CARD_PADDING,
            LightboxContent::Svg {
                surface: SvgSurface::PaperCard,
                ..
            } => SVG_CARD_PADDING,
            LightboxContent::Raster { .. }
            | LightboxContent::Loading { .. }
            | LightboxContent::Error(_) => 0.0,
        }
    }

    fn is_vector(&self) -> bool {
        matches!(self.content, LightboxContent::Svg { .. })
    }

    fn effective_scale(&self) -> f32 {
        self.zoom_mode.scale(|| {
            let Some(size) = self.natural_size() else {
                return 1.0;
            };
            let pad = self.card_padding();
            let fit = viewport::fit_scale(
                self.viewport_bounds.get(),
                size,
                FIT_PADDING + pad * 2.0,
                64.0,
            );
            if self.is_vector() { fit } else { fit.min(1.0) }
        })
    }

    fn card_rect(&self, scale: f32) -> Option<Bounds<Pixels>> {
        let (nw, nh) = self.natural_size()?;
        let bounds = self.viewport_bounds.get();
        let vw = f32::from(bounds.size.width);
        let vh = f32::from(bounds.size.height);
        if vw <= 1.0 || vh <= 1.0 {
            return None;
        }
        let pad = self.card_padding();
        let card_w = nw * scale + pad * 2.0;
        let card_h = nh * scale + pad * 2.0;
        let left = f32::from(bounds.origin.x) + (vw - card_w) * 0.5 + f32::from(self.pan.x);
        let top = f32::from(bounds.origin.y) + (vh - card_h) * 0.5 + f32::from(self.pan.y);
        Some(Bounds {
            origin: point(px(left), px(top)),
            size: Size {
                width: px(card_w),
                height: px(card_h),
            },
        })
    }

    fn clamp_pan(&self, pan: Point<Pixels>, scale: f32) -> Point<Pixels> {
        let Some((nw, nh)) = self.natural_size() else {
            return Point::default();
        };
        let pad = self.card_padding();
        viewport::clamp_pan(
            self.viewport_bounds.get(),
            pan,
            nw * scale + pad * 2.0,
            nh * scale + pad * 2.0,
        )
    }

    fn zoom_to_at(
        &mut self,
        new_scale: f32,
        anchor: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        if self.natural_size().is_none() {
            return;
        }
        let old_scale = self.effective_scale();
        if let Some((scale, pan)) = self.zoom_mode.zoom_to(
            old_scale,
            new_scale,
            self.pan,
            anchor,
            self.viewport_bounds.get(),
        ) {
            self.pan = self.clamp_pan(pan, scale);
            cx.notify();
        }
    }

    fn zoom_by(&mut self, factor: f32, anchor: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if self.natural_size().is_none() {
            return;
        }
        let next = self.effective_scale() * factor;
        self.zoom_to_at(next, anchor, cx);
    }

    fn reset_fit(&mut self, cx: &mut Context<Self>) {
        if self.natural_size().is_none() {
            return;
        }
        self.zoom_mode = ZoomMode::Fit;
        self.pan = Point::default();
        cx.notify();
    }

    fn set_actual_size(&mut self, anchor: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if self.natural_size().is_none() {
            return;
        }
        if anchor.is_some() {
            self.zoom_to_at(1.0, anchor, cx);
        } else {
            self.zoom_mode = ZoomMode::Custom(1.0);
            self.pan = Point::default();
            cx.notify();
        }
    }

    fn ensure_svg_rendered(&mut self, display_scale: f32, window: &Window, cx: &mut Context<Self>) {
        let LightboxContent::Svg {
            tree,
            requested_density,
            raster_task,
            ..
        } = &mut self.content
        else {
            return;
        };
        let bucket = (display_scale.clamp(0.25, 8.0) * 4.0).ceil() / 4.0;
        let density = folio_svg::bounded_raster_density(tree, bucket, crate::svg::PREVIEW_LIMIT);
        if raster_task.is_some() || *requested_density == Some(density) {
            return;
        }
        // Keep one raster job in flight. The completion redraw picks up the latest zoom.
        *requested_density = Some(density);
        let tree = Arc::clone(tree);
        *raster_task = Some(cx.spawn_in(window, async move |view, cx| {
            let rendered = cx
                .background_executor()
                .spawn(async move { crate::svg::rasterize_tree(&tree, density) })
                .await;
            let _ = view.update_in(cx, |view, window, cx| {
                if let LightboxContent::Svg {
                    rendered: current,
                    raster_task,
                    ..
                } = &mut view.content
                {
                    *raster_task = None;
                    if let Some(image) = rendered
                        && let Some(previous) = current.replace(image)
                    {
                        cx.drop_image(previous, Some(window));
                    }
                } else if let Some(image) = rendered {
                    cx.drop_image(image, Some(window));
                }
                cx.notify();
            });
        }));
    }

    fn handle_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.natural_size().is_none() {
            return;
        }
        let steps = match event.delta {
            ScrollDelta::Pixels(delta) => f32::from(delta.y) / 40.0,
            ScrollDelta::Lines(lines) => lines.y,
        };
        if steps == 0.0 {
            return;
        }
        let factor = WHEEL_ZOOM_STEP.powf(steps);
        self.zoom_by(factor, Some(event.position), cx);
    }

    fn handle_left_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if self.ocr.as_ref().is_some_and(|ocr| ocr.read(cx).is_hovered()) {
            return;
        }
        if self.ocr.take().is_some() {
            cx.notify();
            return;
        }
        self.focus_handle.focus(window, cx);
        let scale = self.effective_scale();
        let hit_card = self
            .card_rect(scale)
            .is_some_and(|rect| rect.contains(&event.position));
        if !hit_card {
            cx.emit(LightboxClose);
            return;
        }
        if event.click_count >= 2 {
            match self.zoom_mode {
                ZoomMode::Fit => {
                    if (scale - 1.0).abs() > 0.01 {
                        self.set_actual_size(Some(event.position), cx);
                    } else {
                        self.zoom_to_at(2.0, Some(event.position), cx);
                    }
                }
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
        if event.pressed_button != Some(MouseButton::Left) {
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
        match event.keystroke.key.as_str() {
            "escape" => {
                cx.stop_propagation();
                if self.ocr.take().is_some() {
                    cx.notify();
                } else {
                    cx.emit(LightboxClose);
                }
            }
            "=" | "+" => {
                cx.stop_propagation();
                self.zoom_by(ZOOM_STEP, None, cx);
            }
            "-" | "_" => {
                cx.stop_propagation();
                self.zoom_by(1.0 / ZOOM_STEP, None, cx);
            }
            "0" => {
                cx.stop_propagation();
                self.reset_fit(cx);
            }
            "1" => {
                cx.stop_propagation();
                self.set_actual_size(None, cx);
            }
            _ => {}
        }
    }
}

impl Focusable for ImageLightbox {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ImageLightbox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = self.effective_scale();
        let clamped_pan = self.clamp_pan(self.pan, scale);
        if clamped_pan != self.pan {
            self.pan = clamped_pan;
        }
        self.ensure_svg_rendered(scale * window.scale_factor(), window, cx);

        let bounds_cell = self.viewport_bounds.clone();
        let dragging = self.drag_state.is_some();
        let percent = (scale * 100.0).round() as u32;
        let is_fit = matches!(self.zoom_mode, ZoomMode::Fit);
        let is_actual = !is_fit && percent == 100;
        let palette = crate::theme::palette();
        let backdrop = if palette.is_dark() {
            rgba(0x09090bcc)
        } else {
            rgba(0x18181bb3)
        };

        let mut stage = div()
            .id("image-lightbox-stage")
            .occlude()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .bg(backdrop)
            .key_context("FolioImageLightbox")
            .track_focus(&self.focus_handle)
            .when(dragging, |el| el.cursor(CursorStyle::ClosedHand))
            .on_scroll(cx.listener(|view, event: &ScrollEvent, _, cx| {
                view.handle_scroll(event, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, window, cx| {
                    view.handle_left_mouse_down(event, window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                view.handle_mouse_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, _, _, cx| {
                    view.handle_mouse_up(cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _, _, cx| {
                    view.handle_mouse_up(cx);
                }),
            )
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                view.handle_key_down(event, cx);
            }))
            .child(
                canvas(
                    move |bounds, window, _| {
                        if bounds_cell.replace(bounds) != bounds {
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );

        let has_image = self.natural_size().is_some();

        match &self.content {
            LightboxContent::Loading { .. } => {
                stage = stage.child(
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .px(SPACING.inset_surface)
                                .py(SPACING.stack_tight)
                                .rounded(RADIUS.card)
                                .bg(crate::theme::color(palette.surface))
                                .border_1()
                                .border_color(crate::theme::color(palette.border))
                                .shadow_md()
                                .text_xs()
                                .text_color(crate::theme::color(palette.muted))
                                .child("..."),
                        ),
                );
            }
            LightboxContent::Error(err) => {
                stage = stage.child(
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(SPACING.section)
                        .child(
                            div()
                                .max_w(px(480.))
                                .px(SPACING.inset_surface)
                                .py(SPACING.stack)
                                .rounded(RADIUS.card)
                                .bg(crate::theme::color(palette.surface))
                                .border_1()
                                .border_color(crate::theme::color(palette.border))
                                .shadow(palette.modal_shadow())
                                .text_sm()
                                .text_color(crate::theme::color(palette.muted))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(err.clone()),
                        ),
                );
            }
            LightboxContent::Svg {
                tree,
                initial_image,
                rendered,
                surface,
                ..
            } => {
                let size = tree.size();
                let nw = size.width().max(1.0);
                let nh = size.height().max(1.0);
                let pad = self.card_padding();
                let bounds = self.viewport_bounds.get();
                let vw = f32::from(bounds.size.width);
                let vh = f32::from(bounds.size.height);
                let drawn_w = nw * scale;
                let drawn_h = nh * scale;
                let card_w = drawn_w + pad * 2.0;
                let card_h = drawn_h + pad * 2.0;
                let left = (vw - card_w) * 0.5 + f32::from(self.pan.x);
                let top = (vh - card_h) * 0.5 + f32::from(self.pan.y);

                let card_bg = match surface {
                    SvgSurface::MermaidCard => crate::theme::color(palette.surface),
                    SvgSurface::PaperCard => crate::theme::color(0xffffff),
                };
                let display = rendered.as_ref().or(initial_image.as_ref());
                let card = div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(card_w))
                    .h(px(card_h))
                    .p(px(pad))
                    .rounded(RADIUS.card)
                    .bg(card_bg)
                    .border_1()
                    .border_color(crate::theme::color(palette.border))
                    .shadow(palette.modal_shadow())
                    .cursor(if dragging {
                        CursorStyle::ClosedHand
                    } else {
                        CursorStyle::OpenHand
                    })
                    .when_some(display, |card, image| {
                        card.child(
                            img(image.clone())
                                .w(px(drawn_w))
                                .h(px(drawn_h))
                                .object_fit(ObjectFit::Fill),
                        )
                    });
                stage = stage.child(card);
            }
            LightboxContent::Raster {
                image,
                natural_size: (nw, nh),
            } => {
                let bounds = self.viewport_bounds.get();
                let vw = f32::from(bounds.size.width);
                let vh = f32::from(bounds.size.height);
                let drawn_w = *nw * scale;
                let drawn_h = *nh * scale;
                let left = (vw - drawn_w) * 0.5 + f32::from(self.pan.x);
                let top = (vh - drawn_h) * 0.5 + f32::from(self.pan.y);

                let card = div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(drawn_w))
                    .h(px(drawn_h))
                    .rounded(RADIUS.chip)
                    .overflow_hidden()
                    .bg(crate::theme::color(0xffffff))
                    .shadow(palette.modal_shadow())
                    .cursor(if dragging {
                        CursorStyle::ClosedHand
                    } else {
                        CursorStyle::OpenHand
                    })
                    .child(
                        img(image.clone())
                            .w(px(drawn_w))
                            .h(px(drawn_h))
                            .object_fit(ObjectFit::Fill),
                    );
                stage = stage.child(card);
            }
        }

        // Top-right close button
        stage = stage.child(
            div()
                .id("image-lightbox-close-wrap")
                .absolute()
                .top(SPACING.inset_surface)
                .right(SPACING.inset_surface)
                .rounded(RADIUS.control)
                .bg(crate::theme::color(palette.surface))
                .border_1()
                .border_color(crate::theme::color(palette.border))
                .shadow_md()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(crate::ui::with_folio_tooltip(
                    "image-lightbox-close-tip",
                    "image-lightbox",
                    crate::i18n::media::LIGHTBOX_CLOSE.get(),
                    Button::new("image-lightbox-close")
                        .ghost()
                        .compact()
                        .with_size(px(14.))
                        .h(px(28.))
                        .w(px(28.))
                        .icon(crate::ui::icon(IconName::Close))
                        .accessibility_label(crate::i18n::media::LIGHTBOX_CLOSE.get())
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(LightboxClose);
                        })),
                )),
        );

        if has_image {
            let hud = div()
                .id("image-lightbox-hud")
                .absolute()
                .bottom(SPACING.inset_surface)
                .right(SPACING.inset_surface)
                .h(px(30.))
                .px(SPACING.inset_compact)
                .rounded(RADIUS.control)
                .bg(crate::theme::color(palette.surface))
                .border_1()
                .border_color(crate::theme::color(palette.border))
                .shadow_md()
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .cursor_default()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(crate::ui::with_folio_tooltip(
                    "lightbox-zoom-out-tip",
                    "image-lightbox",
                    crate::i18n::media::IMG_TOOLTIP_ZOOM_OUT,
                    Button::new("lightbox-zoom-out")
                        .ghost()
                        .compact()
                        .with_size(px(14.))
                        .h(px(22.))
                        .w(px(22.))
                        .rounded(RADIUS.chip)
                        .icon(crate::ui::icon(IconName::Minus))
                        .accessibility_label(crate::i18n::media::IMG_TOOLTIP_ZOOM_OUT)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.zoom_by(1.0 / ZOOM_STEP, None, cx);
                        })),
                ))
                .child(
                    div()
                        .id("lightbox-zoom-fit")
                        .px(SPACING.inset_compact)
                        .h(px(22.))
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(crate::theme::color(palette.muted))
                        .hover(|s| s.bg(crate::theme::color(palette.hover)))
                        .folio_tooltip("image-lightbox", crate::i18n::media::IMG_TOOLTIP_FIT.get())
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.reset_fit(cx);
                        }))
                        .child(format!("{percent}%")),
                )
                .child(crate::ui::with_folio_tooltip(
                    "lightbox-zoom-in-tip",
                    "image-lightbox",
                    crate::i18n::media::IMG_TOOLTIP_ZOOM_IN,
                    Button::new("lightbox-zoom-in")
                        .ghost()
                        .compact()
                        .with_size(px(14.))
                        .h(px(22.))
                        .w(px(22.))
                        .rounded(RADIUS.chip)
                        .icon(crate::ui::icon(IconName::Plus))
                        .accessibility_label(crate::i18n::media::IMG_TOOLTIP_ZOOM_IN)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.zoom_by(ZOOM_STEP, None, cx);
                        })),
                ))
                .child(
                    div()
                        .w(px(1.))
                        .h(px(14.))
                        .bg(gpui_kit::rgb(palette.divider)),
                )
                .child(
                    div()
                        .id("lightbox-zoom-actual")
                        .px(SPACING.inset_compact)
                        .h(px(22.))
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .text_xs()
                        .when(is_actual, |btn| {
                            btn.cursor_default()
                                .text_color(crate::theme::color(palette.muted))
                                .opacity(0.5)
                        })
                        .when(!is_actual, |btn| {
                            btn.cursor_pointer()
                                .text_color(crate::theme::color(palette.text))
                                .hover(|s| s.bg(crate::theme::color(palette.hover)))
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.set_actual_size(None, cx);
                                }))
                        })
                        .folio_tooltip("image-lightbox", crate::i18n::media::IMG_TOOLTIP_ACTUAL.get())
                        .child(crate::i18n::media::IMG_ACTUAL_SIZE.get()),
                );
            stage = stage.child(hud);
        }

        stage = stage.children(self.ocr.clone());

        let source = match &self.content {
            LightboxContent::Raster { image, .. } => CopyImage::Raster(image.clone()),
            LightboxContent::Svg { tree, .. } => CopyImage::Svg(tree.clone()),
            _ => return stage.into_any_element(),
        };
        let weak = cx.entity().downgrade();
        stage
            .folio_context_menu(move |menu, _, _| {
                let weak = weak.clone();
                menu.item(source.clone().menu_item())
                    .item(source.clone().ocr_menu_item(move |anchor, task, _, cx| {
                        let _ = weak.update(cx, |view, cx| view.start_ocr(anchor, task, cx));
                    }))
            })
            .into_any_element()
    }
}

struct RemoteImage;

impl Asset for RemoteImage {
    type Source = String;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(uri: String, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move {
            match load_remote_image(&uri, renderer).map_err(std::io::Error::other)? {
                DecodedLightboxImage::Raster { image, .. } => Ok(image),
                DecodedLightboxImage::Svg(tree) => {
                    crate::svg::rasterize_tree(&tree, 1.)
                        .ok_or_else(|| std::io::Error::other("SVG rasterization failed").into())
                }
            }
        }
    }
}

pub(super) fn remote_image_source(uri: &SharedUri) -> Option<ImageSource> {
    let raw = uri.as_ref().trim();
    if !raw.starts_with("http://") && !raw.starts_with("https://") {
        return None;
    }
    let url = raw.to_owned();
    Some(ImageSource::from(move |window: &mut Window, cx: &mut App| {
        window.use_asset::<RemoteImage>(&url, cx)
    }))
}

fn load_remote_image(uri: &str, renderer: SvgRenderer) -> Result<DecodedLightboxImage, String> {
    use std::io::Write;

    let root = crate::storage::data_directory()
        .map_err(|e| e.to_string())?
        .join("cache")
        .join("markdown-images");
    let path = root.join(crate::files::sha256_hex(uri.as_bytes()));
    if let Ok(bytes) = fs::read(&path)
        && let Ok(decoded) = decode_lightbox_bytes(&bytes, false, renderer.clone())
    {
        return Ok(decoded);
    }
    let bytes = fetch_remote_image_bytes(uri)?;
    let decoded = decode_lightbox_bytes(&bytes, false, renderer)?;
    let save = || -> std::io::Result<()> {
        fs::create_dir_all(&root)?;
        let mut file = tempfile::NamedTempFile::new_in(&root)?;
        file.write_all(&bytes)?;
        file.persist(path)?;
        Ok(())
    };
    if let Err(error) = save() {
        eprintln!("Failed to cache Markdown image: {error}");
    }
    Ok(decoded)
}

pub(super) fn load_markdown_image(
    doc_dir: &Path,
    uri: &str,
    svg_renderer: SvgRenderer,
) -> Result<DecodedLightboxImage, String> {
    let raw = uri.trim();
    let (bytes, is_svg_hint) = if raw.starts_with("data:") {
        decode_data_uri(raw).map_err(|err| crate::i18n::media::img_load_failed(&err))?
    } else if raw.starts_with("http://") || raw.starts_with("https://") {
        return load_remote_image(raw, svg_renderer)
            .map_err(|err| crate::i18n::media::img_load_failed(&err));
    } else {
        let path = resolve_markdown_image_path(doc_dir, raw)
            .ok_or_else(|| crate::i18n::media::img_load_failed(&"Invalid image path"))?;
        let is_svg = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        let bytes = fs::read(&path).map_err(|err| crate::i18n::media::img_load_failed(&err))?;
        (bytes, is_svg)
    };

    decode_lightbox_bytes(&bytes, is_svg_hint, svg_renderer)
        .map_err(|err| crate::i18n::media::img_load_failed(&err))
}

fn decode_data_uri(uri: &str) -> Result<(Vec<u8>, bool), String> {
    let rest = uri
        .strip_prefix("data:")
        .ok_or_else(|| "Invalid data URI".to_owned())?;
    let (meta, payload) = rest
        .split_once(',')
        .ok_or_else(|| "Malformed data URI".to_owned())?;
    let lower_meta = meta.to_ascii_lowercase();
    let is_svg = lower_meta.contains("image/svg+xml");
    let is_base64 = lower_meta.split(';').any(|part| part.trim() == "base64");
    let bytes = if is_base64 {
        use base64::Engine as _;
        let compact: String = payload
            .chars()
            .filter(|ch| !ch.is_ascii_whitespace())
            .collect();
        base64::engine::general_purpose::STANDARD
            .decode(compact.as_bytes())
            .map_err(|err| format!("Failed to decode base64 image: {err}"))?
    } else {
        crate::files::percent_decode(payload).into_bytes()
    };
    Ok((bytes, is_svg))
}

fn fetch_remote_image_bytes(uri: &str) -> Result<Vec<u8>, String> {
    let parsed = url::Url::parse(uri).map_err(|err| format!("Invalid image URL: {err}"))?;
    let https = match parsed.scheme() {
        "https" => true,
        "http" => false,
        other => return Err(format!("Unsupported image URL scheme: {other}")),
    };
    let host = parsed
        .host_str()
        .ok_or_else(|| "Image URL missing host".to_owned())?;
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| "Image URL missing port".to_owned())?;
    let mut path = parsed.path().to_owned();
    if path.is_empty() {
        path.push('/');
    }
    if let Some(query) = parsed.query() {
        path.push('?');
        path.push_str(query);
    }
    let resp = crate::http::send(crate::http::RequestOptions {
        https,
        host,
        port,
        method: "GET",
        path: &path,
        headers: &[("Accept", "image/*,*/*;q=0.8")],
        body: &[],
        connect_timeout_ms: 10_000,
        receive_timeout_ms: 20_000,
        use_system_proxy: true,
        use_env_proxy: true,
        max_response_bytes: MAX_REMOTE_IMAGE_BYTES,
        label: "markdown-image",
    })?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("HTTP {}", resp.status));
    }
    Ok(resp.body)
}

pub(super) fn decode_lightbox_bytes(
    bytes: &[u8],
    is_svg_hint: bool,
    svg_renderer: SvgRenderer,
) -> Result<DecodedLightboxImage, String> {
    let guessed = image::guess_format(bytes).ok();
    let treat_as_svg = is_svg_hint
        || (guessed.is_none()
            && std::str::from_utf8(bytes)
                .ok()
                .and_then(extract_svg_text)
                .is_some());

    if treat_as_svg {
        let preprocessed = folio_svg::preprocess_svg_bytes(bytes);
        let options = crate::svg::usvg_options();
        let tree = usvg::Tree::from_data(&preprocessed.bytes, &options)
            .map_err(|err| err.to_string())?;
        return Ok(DecodedLightboxImage::Svg(Arc::new(tree)));
    }

    if let Some(format) = match guessed {
        Some(image::ImageFormat::Gif) => Some(ImageFormat::Gif),
        Some(image::ImageFormat::WebP) => Some(ImageFormat::Webp),
        _ => None,
    } {
        let image = Image::from_bytes(format, bytes.to_vec())
            .to_image_data(svg_renderer)
            .map_err(|err| err.to_string())?;
        let size = image.size(0);
        return Ok(DecodedLightboxImage::Raster {
            image,
            natural_size: (size.width.0.max(1) as f32, size.height.0.max(1) as f32),
        });
    }

    let buffer = decode_static_raster_bgra(bytes)?;
    let (w, h) = buffer.dimensions();
    let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
    Ok(DecodedLightboxImage::Raster {
        image,
        natural_size: (w.max(1) as f32, h.max(1) as f32),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn decodes_base64_and_percent_encoded_data_uris() {
        let png_src = image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 255]));
        let mut encoded_png = Vec::new();
        image::DynamicImage::ImageRgba8(png_src)
            .write_to(
                &mut std::io::Cursor::new(&mut encoded_png),
                image::ImageFormat::Png,
            )
            .expect("encode png");
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&encoded_png);
        let uri = format!("data:image/png;base64,{b64}");

        let (bytes, is_svg) = decode_data_uri(&uri).expect("decode base64 png");
        assert!(!is_svg);
        assert_eq!(bytes, encoded_png);

        let svg_uri = "data:image/svg+xml;utf8,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20width%3D%2210%22%20height%3D%2210%22%2F%3E";
        let (svg_bytes, is_svg) = decode_data_uri(svg_uri).expect("decode utf8 svg");
        assert!(is_svg);
        assert!(std::str::from_utf8(&svg_bytes).unwrap().starts_with("<svg"));
    }

    #[::core::prelude::v1::test]
    fn loads_local_raster_and_svg_markdown_images() {
        let dir = tempfile::tempdir().unwrap();
        let img_dir = dir.path().join("images");
        fs::create_dir_all(&img_dir).unwrap();

        let png_path = img_dir.join("sample 1.png");
        let src = image::RgbaImage::from_pixel(4, 3, image::Rgba([0x11, 0x22, 0x33, 0xff]));
        src.save_with_format(&png_path, image::ImageFormat::Png)
            .unwrap();

        let svg_path = img_dir.join("diagram.svg");
        fs::write(
            &svg_path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80"><rect width="120" height="80"/></svg>"#,
        )
        .unwrap();

        let dummy_svg_renderer = SvgRenderer::new(Arc::new(()));
        let raster = load_markdown_image(dir.path(), "images/sample%201.png", dummy_svg_renderer.clone())
            .expect("load local png");
        match raster {
            DecodedLightboxImage::Raster { natural_size, .. } => {
                assert_eq!(natural_size, (4.0, 3.0));
            }
            DecodedLightboxImage::Svg(_) => panic!("expected raster image"),
        }

        let vector = load_markdown_image(dir.path(), "images/diagram.svg", dummy_svg_renderer)
            .expect("load local svg");
        match vector {
            DecodedLightboxImage::Svg(tree) => {
                let sz = tree.size();
                assert_eq!((sz.width(), sz.height()), (120.0, 80.0));
            }
            DecodedLightboxImage::Raster { .. } => panic!("expected svg image"),
        }
    }
}
