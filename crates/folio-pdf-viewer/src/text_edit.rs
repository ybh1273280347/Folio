use super::*;
use folio_pdf::edit::{EditDocument, Paragraph};
use folio_ui::FolioTooltipExt as _;
use gpui_kit::component::input::{Textarea, TextareaState};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct EditMode {
    document: Option<Arc<EditDocument>>,
    pages: HashMap<usize, Vec<Arc<Paragraph>>>,
    loading: Option<gpui::Task<()>>,
    draft: Option<Draft>,
}

struct Draft {
    page: usize,
    block: Arc<Paragraph>,
    input: Entity<TextareaState>,
    saving: bool,
    dirty: bool,
    _observe: Subscription,
    backdrop: Option<(NormRect, Arc<RenderImage>)>,
    _backdrop_task: Option<gpui::Task<()>>,
}

impl PdfView {
    pub(super) fn discard_draft(&mut self) {
        if let Some(draft) = self.text_edit.as_mut().and_then(|m| m.draft.take())
            && let Some((_, image)) = draft.backdrop
        {
            self.pending_drops.push(image);
        }
    }

    fn place_caret(
        &mut self,
        page: usize,
        block: &Arc<Paragraph>,
        pos: NormPoint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scale = render_scale(
            self.page_width(),
            window.scale_factor(),
            1.,
            self.dims[page].0,
        );
        if let Some(d) = self.text_edit.as_ref().and_then(|m| m.draft.as_ref()) {
            if d.saving {
                return;
            }
            if page == d.page && d.block.rect == block.rect && d.block.text == block.text {
                d.input.update(cx, |s, cx| s.focus(window, cx));
                return;
            }
            if d.dirty || d.input.read(cx).value().as_ref() != d.block.text.as_str() {
                d.input.update(cx, |s, cx| s.focus(window, cx));
                return;
            }
        }
        self.discard_draft();
        let Some(mode) = &mut self.text_edit else {
            return;
        };
        let byte = block.hit(pos);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .soft_wrap(true)
                .auto_grow(1, 64)
        });
        input.update(cx, |s, cx| {
            s.set_value(block.text.clone(), window, cx);
            s.focus(window, cx);
            s.set_selected_range(byte..byte, cx);
        });
        // Keep typing on the GPUI fast path: only notify PdfView when dirty
        // state flips, never re-rendering the PDF page or viewer per keystroke.
        let observe = cx.observe(&input, |this, input, cx| {
            let Some(d) = this.text_edit.as_mut().and_then(|m| m.draft.as_mut()) else {
                return;
            };
            let dirty = input.read(cx).value().as_ref() != d.block.text.as_str();
            if dirty != d.dirty {
                d.dirty = dirty;
                cx.notify();
            }
        });
        let bg_block = block.clone();
        let check_block = block.clone();
        let backdrop_task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (rect, pixels) = bg_block.backdrop(scale)?;
                    let image = raster::bgra_to_image(pixels)?;
                    Ok::<_, String>((rect, image))
                })
                .await;
            if let Ok(patch) = result {
                let _ = this.update(cx, |this, cx| {
                    let Some(d) = this.text_edit.as_mut().and_then(|m| m.draft.as_mut()) else {
                        return;
                    };
                    if d.page == page && Arc::ptr_eq(&d.block, &check_block) {
                        if let Some((_, old)) = d.backdrop.replace(patch) {
                            this.pending_drops.push(old);
                        }
                        cx.notify();
                    }
                });
            }
        });
        mode.draft = Some(Draft {
            page,
            block: block.clone(),
            input,
            saving: false,
            dirty: false,
            _observe: observe,
            backdrop: None,
            _backdrop_task: Some(backdrop_task),
        });
        cx.notify();
    }

    pub fn is_editing_text(&self) -> bool {
        self.text_edit.is_some()
    }

    pub fn toggle_text_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mode) = &self.text_edit {
            if let Some(draft) = &mode.draft {
                if draft.saving {
                    return;
                }
                if draft.dirty || draft.input.read(cx).value().as_ref() != draft.block.text.as_str()
                {
                    draft.input.update(cx, |input, cx| input.focus(window, cx));
                    return;
                }
            }
            self.discard_draft();
            self.text_edit = None;
        } else {
            self.text_sel = None;
            self.sel_drag = None;
            self.palette_open = false;
            self.text_edit = Some(EditMode::default());
        }
        cx.emit(PdfEvent::EditModeChanged);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn cancel_text_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mode) = &mut self.text_edit else {
            return;
        };
        if mode.draft.as_ref().is_some_and(|d| d.saving) {
            return;
        }
        if mode.draft.is_none() {
            self.text_edit = None;
            cx.emit(PdfEvent::EditModeChanged);
        } else {
            self.discard_draft();
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    // Only one parse at a time. Dropping the mode on exit or document replacement
    // cancels publication of the previous revision's page indexes.
    pub(super) fn load_edit_blocks(
        &mut self,
        visible: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(mode) = &mut self.text_edit else {
            return;
        };
        mode.pages.retain(|page, _| visible.contains(page));
        if mode.loading.is_some() {
            return;
        }
        let Some(page) = visible
            .take_while(|&i| i < self.dims.len())
            .find(|i| !mode.pages.contains_key(i))
        else {
            return;
        };
        let Some(pdf) = self.pdf.clone() else { return };
        let document = mode.document.clone();
        let task = cx.background_executor().spawn(async move {
            let doc = match document {
                Some(doc) => doc,
                None => Arc::new(EditDocument::open(&pdf)?),
            };
            let blocks = doc.blocks(page)?;
            Ok::<_, String>((doc, blocks))
        });
        mode.loading = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(mode) = &mut this.text_edit else {
                    return;
                };
                mode.loading = None;
                match result {
                    Ok((doc, blocks)) => {
                        mode.document = Some(doc);
                        mode.pages.insert(page, blocks);
                    }
                    Err(error) => {
                        if mode.document.is_none() {
                            this.text_edit = None;
                            cx.emit(PdfEvent::EditModeChanged);
                        } else {
                            mode.pages.insert(page, Vec::new());
                        }
                        cx.emit(PdfEvent::EditFailed(error));
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn text_save_failed(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.text_edit.as_mut().and_then(|m| m.draft.as_mut()) {
            draft.saving = false;
            cx.notify();
        }
    }

    fn save_block(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.text_edit.as_mut().and_then(|m| m.draft.as_mut()) else {
            return;
        };
        if draft.saving {
            return;
        }
        let text = draft.input.read(cx).value().to_string();
        if text == draft.block.text {
            self.cancel_text_edit(window, cx);
            return;
        }
        draft.saving = true;
        cx.emit(PdfEvent::SaveParagraph {
            paragraph: draft.block.clone(),
            text,
        });
        cx.notify();
    }

    pub(super) fn edit_overlay(
        &self,
        page: usize,
        w: f32,
        h: f32,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let mode = self.text_edit.as_ref()?;
        let style = (self.style)();
        let active = mode.draft.as_ref().filter(|d| d.page == page);
        let mut layer = div().absolute().inset_0().occlude();

        for (index, block) in mode.pages.get(&page).into_iter().flatten().enumerate() {
            if active.is_some_and(|d| d.block.rect == block.rect && d.block.text == block.text) {
                continue;
            }
            let r = block.rect;
            let block = block.clone();
            layer = layer.child(
                div()
                    .id((SharedString::from(format!("pdf-block-{page}")), index))
                    .absolute()
                    .left(px(r.x * w - 3.))
                    .top(px(r.y * h - 3.))
                    .w(px(r.w * w + 6.))
                    .h(px(r.h * h + 6.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(Hsla {
                        a: 0.46,
                        ..style.accent
                    })
                    .cursor(gpui::CursorStyle::IBeam)
                    .hover(move |s| s.border_color(style.accent))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if let Some(pos) = this.point_to_page_clamped(ev.position, page) {
                                this.place_caret(page, &block, pos, window, cx);
                            }
                        }),
                    ),
            );
        }

        if let Some(draft) = active {
            let r = draft.block.rect;
            // Clean page background with only the active paragraph's glyphs erased.
            if let Some((patch_rect, image)) = &draft.backdrop {
                layer = layer.child(
                    img(image.clone())
                        .absolute()
                        .left(px(patch_rect.x * w))
                        .top(px(patch_rect.y * h))
                        .w(px(patch_rect.w * w))
                        .h(px(patch_rect.h * h)),
                );
            } else {
                layer = layer.child(
                    div()
                        .absolute()
                        .left(px((r.x * w - 2.).max(0.)))
                        .top(px((r.y * h - 2.).max(0.)))
                        .w(px((r.w * w + 4.).min(w)))
                        .h(px((r.h * h + 4.).min(h)))
                        .bg(gpui::Rgba {
                            r: 1.,
                            g: 1.,
                            b: 1.,
                            a: 1.,
                        }),
                );
            }

            let left_px = (r.x * w - 3.).max(0.);
            let top_px = (r.y * h - 3.).max(0.);
            let max_box_w = (w - left_px - 4.).max(r.w * w + 6.);
            let slack = if draft.block.is_single_line { 24. } else { 8. };
            let box_w = (r.w * w + 6. + slack).min(max_box_w);
            let font_px = (draft.block.font_size * h).clamp(9., 96.);
            let line_h_px = (draft.block.line_height * h).max(font_px * 1.15);
            let text_color = gpui::Rgba {
                r: draft.block.color[0],
                g: draft.block.color[1],
                b: draft.block.color[2],
                a: 1.,
            };

            let editor_box = div()
                .id("pdf-block-input")
                .w(px(box_w))
                .min_h(px(r.h * h + 6.))
                .px(px(2.))
                .py(px(2.))
                .rounded(px(3.))
                .border_1()
                .border_color(style.accent)
                .cursor(gpui::CursorStyle::IBeam)
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .capture_action(cx.listener(
                    |this, _: &gpui_kit::base::input::Escape, window, cx| {
                        this.cancel_text_edit(window, cx);
                        cx.stop_propagation();
                    },
                ))
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        this.cancel_text_edit(window, cx);
                    } else if ev.keystroke.modifiers.control && ev.keystroke.key == "enter" {
                        this.save_block(window, cx);
                    } else {
                        // Windows translates unhandled key downs into WM_CHAR.
                        return;
                    }
                    cx.stop_propagation();
                }))
                .child(
                    Textarea::new(&draft.input)
                        .appearance(false)
                        .bordered(false)
                        .disabled(draft.saving)
                        .w_full()
                        .text_size(px(font_px))
                        .line_height(px(line_h_px))
                        .text_color(text_color)
                        .when(draft.block.bold, |s| s.font_weight(FontWeight::BOLD))
                        .when(draft.block.italic, |s| s.italic()),
                );

            let action_bar = div()
                .rounded(px(6.))
                .border_1()
                .border_color(style.accent)
                .shadow(style.popover_shadow())
                .bg(style.surface)
                .text_color(style.header_fg)
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .h(px(32.))
                        .px(px(4.))
                        .gap(px(4.))
                        .child(
                            self.icon_control("pdf-cancel-block", IconName::Close, false)
                                .folio_tooltip(
                                    "pdf-viewport",
                                    self.tip_text(self.strings.cancel_edit),
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.cancel_text_edit(window, cx)
                                })),
                        )
                        .child(
                            self.icon_control("pdf-save-block", IconName::Check, true)
                                .folio_tooltip(
                                    "pdf-viewport",
                                    self.tip_text(self.strings.save_text),
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.save_block(window, cx)
                                })),
                        ),
                );

            let place_above = r.bottom() * h + 44. > h && top_px >= 42.;
            if place_above {
                layer = layer
                    .child(
                        div()
                            .absolute()
                            .left(px(left_px))
                            .top(px((top_px - 38.).max(0.)))
                            .w(px(box_w))
                            .flex()
                            .justify_end()
                            .child(action_bar),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(left_px))
                            .top(px(top_px))
                            .child(editor_box),
                    );
            } else {
                // Keep editor box and action bar in one flex column so auto-growing
                // lines smoothly push the buttons down without re-rendering PdfView.
                layer = layer.child(
                    div()
                        .absolute()
                        .left(px(left_px))
                        .top(px(top_px))
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap(px(6.))
                        .child(editor_box)
                        .child(action_bar),
                );
            }
        }
        Some(layer)
    }
}
