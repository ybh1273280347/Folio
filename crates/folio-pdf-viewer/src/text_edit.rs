use super::*;
use folio_pdf::edit::{EditDocument, Paragraph, ParagraphLayout, PreviewSession};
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
    _observe: Subscription,
    selection: std::ops::Range<usize>,
    text: SharedString,
    rendered_text: SharedString,
    scale: f32,
    session: Option<PreviewSession>,
    in_flight: bool,
    _preview_task: Option<gpui::Task<()>>,
    preview: Option<(NormRect, Arc<RenderImage>)>,
    layout: ParagraphLayout,
    anchor: Option<usize>,
}

impl PdfView {
    pub(super) fn discard_draft(&mut self) {
        if let Some(draft) = self.text_edit.as_mut().and_then(|m| m.draft.take())
            && let Some((_, image)) = draft.preview
        {
            self.pending_drops.push(image);
        }
    }

    fn update_draft(&mut self, input: Entity<TextareaState>, cx: &mut Context<Self>) {
        let Some(d) = self.text_edit.as_mut().and_then(|m| m.draft.as_mut()) else {
            return;
        };
        let state = input.read(cx);
        let text = state.value();
        let selection = state.selected_range();
        if selection != d.selection {
            d.selection = selection;
            cx.notify();
        }
        if text == d.text {
            return;
        }
        d.text = text.clone();
        if text.as_ref() == d.block.text.as_str() {
            if let Some((_, old)) = d.preview.take() {
                self.pending_drops.push(old);
            }
            d.layout = d.block.layout();
            d.rendered_text = text;
            cx.notify();
            return;
        }
        cx.notify();
        self.kick_preview(cx);
    }

    // Single-flight latest-wins preview worker: starts immediately (0ms wait)
    // when idle, and coalesces intermediate keystrokes while busy without piling
    // up concurrent background jobs or freezing continuous input.
    fn kick_preview(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.text_edit.as_mut().and_then(|m| m.draft.as_mut()) else {
            return;
        };
        if d.in_flight || d.text == d.rendered_text {
            return;
        }
        if d.text.as_ref() == d.block.text.as_str() {
            if let Some((_, old)) = d.preview.take() {
                self.pending_drops.push(old);
            }
            d.layout = d.block.layout();
            d.rendered_text = d.text.clone();
            cx.notify();
            return;
        }
        d.in_flight = true;
        let target_text = d.text.clone();
        let bg_text = target_text.clone();
        let scale = d.scale;
        let block = d.block.clone();
        let session = d.session.take();
        d._preview_task = Some(cx.spawn(async move |this, cx| {
            let (session, outcome) = cx
                .background_executor()
                .spawn(async move {
                    let mut session = match session {
                        Some(s) => s,
                        None => match block.open_preview() {
                            Ok(s) => s,
                            Err(e) => return (None, Err(e)),
                        },
                    };
                    let outcome = session
                        .render_preview(&bg_text, scale)
                        .and_then(|frame| {
                            let image = raster::bgra_to_image(frame.pixels)?;
                            Ok((frame.patch_rect, image, frame.layout))
                        });
                    (Some(session), outcome)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut should_continue = false;
                if let Some(d) = this.text_edit.as_mut().and_then(|m| m.draft.as_mut()) {
                    d.in_flight = false;
                    d.session = session;
                    d.rendered_text = target_text;
                    match outcome {
                        Ok((patch_rect, image, layout)) => {
                            // Only publish if the user has not already reverted to original text.
                            if d.text.as_ref() != d.block.text.as_str() {
                                if let Some((_, old)) = d.preview.replace((patch_rect, image)) {
                                    this.pending_drops.push(old);
                                }
                                d.layout = layout.unwrap_or_else(|| d.block.layout());
                            } else {
                                this.pending_drops.push(image);
                            }
                        }
                        Err(error) => cx.emit(PdfEvent::EditFailed(error)),
                    }
                    should_continue = d.text != d.rendered_text;
                    cx.notify();
                }
                if should_continue {
                    this.kick_preview(cx);
                }
            });
        }));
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
        if let Some(d) = self.text_edit.as_mut().and_then(|m| m.draft.as_mut()) {
            if d.saving {
                return;
            }
            if page == d.page && d.block.rect == block.rect && d.block.text == block.text {
                let byte = d.layout.hit(pos);
                d.anchor = Some(byte);
                d.scale = scale;
                d.input.update(cx, |s, cx| {
                    s.focus(window, cx);
                    s.set_selected_range(byte..byte, cx);
                });
                return;
            }
            if d.input.read(cx).value().as_ref() != d.block.text.as_str() {
                d.input.update(cx, |s, cx| s.focus(window, cx));
                return;
            }
        }
        self.discard_draft();
        let Some(mode) = &mut self.text_edit else {
            return;
        };
        let byte = block.hit(pos);
        let input = cx.new(|cx| TextareaState::new(window, cx));
        input.update(cx, |s, cx| {
            s.set_value(block.text.clone(), window, cx);
            s.focus(window, cx);
            s.set_selected_range(byte..byte, cx);
        });
        let observe = cx.observe(&input, |this, input, cx| this.update_draft(input, cx));
        let warm_block = block.clone();
        let warm_task = cx.spawn(async move |this, cx| {
            let opened = cx
                .background_executor()
                .spawn(async move { warm_block.open_preview().ok() })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut should_kick = false;
                if let Some(d) = this.text_edit.as_mut().and_then(|m| m.draft.as_mut()) {
                    d.in_flight = false;
                    d.session = opened;
                    should_kick = d.text != d.rendered_text;
                }
                if should_kick {
                    this.kick_preview(cx);
                }
            });
        });
        let initial_text: SharedString = block.text.clone().into();
        mode.draft = Some(Draft {
            page,
            block: block.clone(),
            layout: block.layout(),
            input,
            saving: false,
            selection: byte..byte,
            text: initial_text.clone(),
            rendered_text: initial_text,
            scale,
            session: None,
            in_flight: true,
            _preview_task: Some(warm_task),
            preview: None,
            _observe: observe,
            anchor: Some(byte),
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
                if draft.input.read(cx).value().as_ref() != draft.block.text.as_str() {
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
        let mut layer = div()
            .absolute()
            .inset_0()
            .block_mouse_except_scroll()
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if ev.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                let Some(pos) = this.point_to_page_clamped(ev.position, page) else {
                    return;
                };
                let Some(d) = this
                    .text_edit
                    .as_ref()
                    .and_then(|m| m.draft.as_ref())
                    .filter(|d| d.page == page && !d.saving)
                else {
                    return;
                };
                if let Some(anchor) = d.anchor {
                    let byte = d.layout.hit(pos);
                    d.input.update(cx, |s, cx| {
                        s.set_selected_range_with_direction(
                            anchor.min(byte)..anchor.max(byte),
                            byte < anchor,
                            cx,
                        )
                    });
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(d) = this.text_edit.as_mut().and_then(|m| m.draft.as_mut()) {
                        d.anchor = None;
                    }
                }),
            );

        // Overlay only the cropped native-PDF patch for the active paragraph so the
        // full-page texture stays untouched while showing exact PDF typography.
        if let Some((patch_rect, image)) = active.and_then(|d| d.preview.as_ref()) {
            layer = layer.child(
                img(image.clone())
                    .absolute()
                    .left(px(patch_rect.x * w))
                    .top(px(patch_rect.y * h))
                    .w(px(patch_rect.w * w))
                    .h(px(patch_rect.h * h)),
            );
        }

        for (index, block) in mode.pages.get(&page).into_iter().flatten().enumerate() {
            let editing =
                active.filter(|d| d.block.rect == block.rect && d.block.text == block.text);
            let r = editing.map_or(block.rect, |d| d.layout.rect);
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
                        a: if editing.is_some() { 1. } else { 0.46 },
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
            let r = draft.layout.rect;
            let caret = draft.layout.caret(draft.input.read(cx).cursor());
            if !draft.selection.is_empty() {
                for (offset, cell) in &draft.layout.carets {
                    if draft.selection.contains(offset) {
                        layer = layer.child(
                            div()
                                .absolute()
                                .left(px(cell.x * w))
                                .top(px(cell.y * h))
                                .w(px(cell.w * w))
                                .h(px(cell.h * h))
                                .bg(Hsla {
                                    a: 0.25,
                                    ..style.accent
                                }),
                        );
                    }
                }
            }
            layer = layer.child(
                div()
                    .absolute()
                    .left(px(caret.x * w))
                    .top(px(caret.y * h))
                    .w(px(1.5))
                    .h(px(caret.h * h))
                    .bg(style.accent),
            );
            // Keep native IME, undo and clipboard handling at the PDF caret.
            // Only the page renderer paints text, including unsaved changes.
            layer = layer.child(
                div()
                    .id("pdf-block-input")
                    .absolute()
                    .left(px(caret.x * w))
                    .top(px(caret.y * h))
                    .w(px(1.))
                    .h(px(1.))
                    .overflow_hidden()
                    .opacity(0.)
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
                            .disabled(draft.saving)
                            .w(px(160.))
                            .h(px(32.)),
                    ),
            );
            let top = if r.bottom() * h + 40. <= h {
                r.bottom() * h + 6.
            } else {
                (r.y * h - 40.).max(0.)
            };
            layer = layer.child(
                div()
                    .absolute()
                    .top(px(top))
                    .right(px(((1. - r.right()) * w).max(0.)))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(style.accent)
                    .shadow(style.popover_shadow())
                    .bg(style.surface)
                    .text_color(style.header_fg)
                    .block_mouse_except_scroll()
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
                    ),
            );
        }
        Some(layer)
    }
}
