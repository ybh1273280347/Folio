//! PDF lifetime follows the visible workspace pane; the GPUI viewer owns page
//! virtualization, off-thread rendering, zoom anchoring, fit-to-viewport,
//! Chrome-style fluorescent highlights, and box-selection of effective content.
use crate::{
    annotations::{self, AnnotationItem, AnnotationRect, HIGHLIGHT_COLORS},
    math::{MathDisplaySize, MathReady, MathRenderer},
    ui,
};
use gpui::{MouseButton, Subscription};
use gpui_kit::assets::IconName;
use gpui_kit::base::{HandleEdge, StyledExt, resize_handle, text::MarkdownExtensions};
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_pdf::{Highlight, NormRect, PdfStyle, PdfView};
use std::{path::PathBuf, rc::Rc};

pub enum PdfPaneEvent {
    AskAi { path: PathBuf, text: String },
    MarksSaved { path: PathBuf, items: Vec<AnnotationItem> },
    SaveFailed(String),
    SendToCanvas {
        path: PathBuf,
        annotation_id: u64,
        page_1based: usize,
        quote: String,
        rects: Vec<AnnotationRect>,
    },
    OpenCanvasBacklink(crate::canvas::CanvasBacklink),
}
impl EventEmitter<PdfPaneEvent> for PdfPane {}

#[derive(Clone)]
struct PdfAnnotationsResizeDrag;

impl Render for PdfAnnotationsResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub struct PdfPane {
    path: PathBuf,
    view: Option<Entity<PdfView>>,
    visible: bool,
    annotations: Vec<AnnotationItem>,
    canvas_backlinks: Vec<crate::canvas::CanvasBacklink>,
    active_annotation: Option<(u64, Point<Pixels>)>,
    editing_note: bool,
    new_note: Option<AnnotationItem>,
    selected_annotation_id: Option<u64>,
    editing_drawer_annotation_id: Option<u64>,
    annotation_list_focus: FocusHandle,
    annotation_list_scroll: ScrollHandle,
    annotation_comment_input: Entity<TextareaState>,
    drawer_comment_input: Entity<TextareaState>,
    annotations_drawer_open: bool,
    annotations_drawer_width: f32,
    annotations_drawer_drag: Option<(f32, f32)>,
    pending_jump_page: Option<usize>,
    translate: crate::translate::TranslatePopover,
    _math: Entity<MathRenderer>,
    md_extensions: MarkdownExtensions,
    _subscriptions: Vec<Subscription>,
}

impl PdfPane {
    pub fn path(&self) -> &std::path::Path { &self.path }

    pub fn is_outline_open(&self, cx: &App) -> bool {
        self.view.as_ref().is_some_and(|v| v.read(cx).is_outline_open())
    }

    pub fn toggle_outline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.view.clone() {
            view.update(cx, |v, cx| {
                v.toggle_outline(cx);
                v.focus_viewer(window, cx);
            });
        }
        cx.notify();
    }

    pub fn is_search_open(&self, cx: &App) -> bool {
        self.view.as_ref().is_some_and(|v| v.read(cx).is_search_open())
    }

    pub fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.view.clone() {
            view.update(cx, |v, cx| v.toggle_search(window, cx));
        }
        cx.notify();
    }

    pub fn is_annotations_open(&self) -> bool {
        self.annotations_drawer_open
    }

    pub fn toggle_annotations_drawer(&mut self, cx: &mut Context<Self>) {
        self.annotations_drawer_open = !self.annotations_drawer_open;
        cx.notify();
    }

    pub fn annotation_note_count(&self) -> usize {
        self.annotations.iter().filter(|item| item.has_note()).count()
    }

    pub fn jump_to_page(&mut self, page_1based: usize, cx: &mut Context<Self>) {
        let target = page_1based.saturating_sub(1);
        if let Some(view) = &self.view {
            view.update(cx, |v, cx| v.flash_to_page(target, cx));
        } else {
            self.pending_jump_page = Some(target);
        }
    }

    pub fn sync_annotations(&mut self, items: &[AnnotationItem], cx: &mut Context<Self>) {
        // Close inputs whose record changed so stale text cannot overwrite a tool edit.
        let unchanged = |id: &u64| items.iter().find(|item| item.id == *id)
            .is_some_and(|item| self.annotations.iter().any(|old| old == item));
        self.active_annotation = self.active_annotation.filter(|(id, _)| *id == 0 || unchanged(id));
        self.editing_drawer_annotation_id = self.editing_drawer_annotation_id.filter(unchanged);
        self.selected_annotation_id = self.selected_annotation_id.filter(|id| items.iter().any(|item| item.id == *id));
        self.annotations = items.to_vec();
        self.sync_highlights(cx);
        cx.notify();
    }
    pub fn new(
        path: PathBuf,
        math: Entity<MathRenderer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let annotations = annotations::load_annotations(&path);
        let md_extensions = crate::markdown::extensions::markdown_extensions(
            &math,
            MathDisplaySize::Ai,
            cx,
        );
        let math_sub = cx.subscribe(&math, |_, _, event: &MathReady, cx| {
            if matches!(event, MathReady::Ready) {
                cx.notify();
            }
        });
        let annotation_comment_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .submit_on_enter(true)
                .placeholder(crate::i18n::media::PDF_ANN_PLACEHOLDER.get())
        });
        let sub = cx.subscribe_in(
            &annotation_comment_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_active_annotation_comment(cx);
                    if this.active_annotation.is_none() {
                        this.annotation_list_focus.focus(window, cx);
                    }
                }
            },
        );
        let drawer_comment_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .submit_on_enter(true)
                .placeholder(crate::i18n::media::PDF_ANN_PLACEHOLDER.get())
        });
        let drawer_sub = cx.subscribe_in(
            &drawer_comment_input,
            window,
            |this, state, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    if let Some(id) = this.editing_drawer_annotation_id {
                        let comment = state.read(cx).value().trim().to_string();
                        this.save_drawer_comment(id, comment, cx);
                    }
                }
            },
        );
        let mut this = Self {
            path,
            view: None,
            visible: true,
            annotations,
            canvas_backlinks: Vec::new(),
            active_annotation: None,
            editing_note: false,
            new_note: None,
            selected_annotation_id: None,
            editing_drawer_annotation_id: None,
            annotation_list_focus: cx.focus_handle(),
            annotation_list_scroll: ScrollHandle::new(),
            annotation_comment_input,
            drawer_comment_input,
            annotations_drawer_open: false,
            annotations_drawer_width: 268.0,
            annotations_drawer_drag: None,
            pending_jump_page: None,
            translate: crate::translate::TranslatePopover::default(),
            _math: math,
            md_extensions,
            _subscriptions: vec![sub, drawer_sub, math_sub],
        };
        this.view = Some(this.open_view(window, cx));
        this
    }

    fn color_hsla(name: &str) -> Hsla {
        let hex = HIGHLIGHT_COLORS
            .iter()
            .find(|(n, _, _)| *n == name)
            .map(|(_, _, h)| *h)
            .unwrap_or(0xfacc15);
        gpui_kit::rgb(hex).into()
    }

    pub fn set_canvas_backlinks(
        &mut self,
        links: Vec<crate::canvas::CanvasBacklink>,
        cx: &mut Context<Self>,
    ) {
        if self.canvas_backlinks == links {
            return;
        }
        self.canvas_backlinks = links;
        self.sync_highlights(cx);
        cx.notify();
    }

    fn canvas_links_for_annotation(&self, id: u64) -> Vec<crate::canvas::CanvasBacklink> {
        let key = format!("pdf_ann:{id}");
        self.canvas_backlinks
            .iter()
            .filter(|l| l.anchor_ref == key)
            .cloned()
            .collect()
    }

    fn build_highlights(&self) -> Vec<Highlight> {
        self.annotations
            .iter()
            .map(|a| {
                let rects: Vec<NormRect> = a
                    .rects
                    .iter()
                    .map(|r| NormRect {
                        x: r.x,
                        y: r.y,
                        w: r.w,
                        h: r.h,
                    })
                    .collect();
                let region = a.region.map(|r| NormRect {
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                });
                let key = format!("pdf_ann:{}", a.id);
                let has_canvas = self.canvas_backlinks.iter().any(|l| l.anchor_ref == key);
                Highlight {
                    has_note: a.has_note(),
                    has_canvas,
                    selected: self.selected_annotation_id == Some(a.id),
                    id: a.id,
                    page: a.page,
                    quote: a.quote.clone(),
                    occurrence: a.occurrence,
                    color: Self::color_hsla(&a.color).alpha(if a.color.is_empty() { 0. } else { 1. }),
                    region,
                    rects,
                }
            })
            .collect()
    }

    fn sync_highlights(&self, cx: &mut Context<Self>) {
        let Some(view) = &self.view else {
            return;
        };
        let highlights = self.build_highlights();
        view.update(cx, |v, cx| v.set_highlights(highlights, cx));
    }

    fn open_view(&self, window: &mut Window, cx: &mut Context<Self>) -> Entity<PdfView> {
        let style = Rc::new(|| {
            let p = crate::theme::palette();
            PdfStyle {
                bg: gpui_kit::rgb(p.background).into(),
                canvas_bg: p.island_canvas().into(),
                border: p.subtle_border().into(),
                placeholder_bg: gpui_kit::rgb(p.surface).into(),
                placeholder_fg: gpui_kit::rgb(p.muted).into(),
                header_fg: gpui_kit::rgb(p.text).into(),
                header_muted: gpui_kit::rgb(p.muted).into(),
                surface: p.elevated_surface().into(),
                card_border: p.card_border().into(),
                hover: gpui_kit::rgb(p.hover).into(),
                pressed: gpui_kit::rgb(p.pressed).into(),
                accent: gpui_kit::rgb(p.accent).into(),
                is_dark: p.is_dark(),
            }
        });
        let path = self.path.clone();
        let view = cx.new(|cx| PdfView::new(path, style, Rc::new(|| 1.), window, cx));
        let palette: Vec<(SharedString, Hsla)> = HIGHLIGHT_COLORS
            .iter()
            .map(|(id, _label, hex)| (SharedString::from(*id), gpui_kit::rgb(*hex).into()))
            .collect();
        let weak = cx.entity().downgrade();
        let weak_click = weak.clone();
        let weak_translate = weak.clone();
        let weak_ask_ai = weak.clone();
        let weak_clear = weak.clone();
        let weak_canvas = weak.clone();
        let weak_canvas_badge = weak.clone();
        let pending_jump = self.pending_jump_page;
        let highlights = self.build_highlights();
        view.update(cx, |v, cx| {
            v.set_highlight_palette(palette, cx);
            v.set_on_create_annotation(Rc::new(
                move |page, quote, occurrence, rects, region, color, open_comment, window, cx| {
                    let weak = weak.clone();
                    let color = color.to_string();
                    // Keep the action's window position across the deferred pane update.
                    let comment_anchor = open_comment.then(|| window.mouse_position());
                    window.defer(cx, move |window, cx| {
                        if let Some(pane) = weak.upgrade() {
                            pane.update(cx, |this, cx| {
                                this.on_pdf_create_annotation(
                                    page,
                                    quote,
                                    occurrence,
                                    rects,
                                    region,
                                    color,
                                    comment_anchor,
                                    window,
                                    cx,
                                );
                            });
                        }
                    });
                },
            ));
            v.set_on_highlight(Rc::new(move |id, _double_click, window, cx| {
                let weak_click = weak_click.clone();
                let anchor = window.mouse_position();
                window.defer(cx, move |window, cx| {
                    if let Some(pane) = weak_click.upgrade() {
                        pane.update(cx, |this, cx| {
                            this.selected_annotation_id = Some(id);
                            this.new_note = None;
                            // Match Markdown: clicking a note opens the editor directly;
                            // clicking a pure highlight opens the lightweight highlight card.
                            if this.annotations.iter().any(|item| item.id == id && item.has_note()) {
                                this.open_annotation_card(id, anchor, window, cx);
                            } else {
                                this.active_annotation = Some((id, anchor));
                                this.editing_note = false;
                                this.editing_drawer_annotation_id = None;
                                this.annotation_list_focus.focus(window, cx);
                                cx.notify();
                            }
                            this.sync_highlights(cx);
                        });
                    }
                });
            }));
            v.set_on_translate(Rc::new(move |text, window, cx| {
                let weak_translate = weak_translate.clone();
                let anchor = window.mouse_position();
                window.defer(cx, move |_, cx| {
                    if let Some(pane) = weak_translate.upgrade() {
                        pane.update(cx, |pane, cx| {
                            crate::translate::TranslatePopover::open_and_translate(
                                pane,
                                text,
                                Some(anchor),
                                cx,
                                |this| &mut this.translate,
                            );
                        });
                    }
                });
            }));
            v.set_on_ask_ai(Rc::new(move |text, window, cx| {
                let weak_ask_ai = weak_ask_ai.clone();
                window.defer(cx, move |_, cx| {
                    if let Some(pane) = weak_ask_ai.upgrade() {
                        pane.update(cx, |pane, cx| {
                            let path = pane.path.clone();
                            cx.emit(PdfPaneEvent::AskAi { path, text });
                        });
                    }
                });
            }));
            v.set_on_clear_highlight(Rc::new(move |page, erase_rects, box_rect, window, cx| {
                let weak_clear = weak_clear.clone();
                window.defer(cx, move |_, cx| {
                    if let Some(pane) = weak_clear.upgrade() {
                        pane.update(cx, |pane, cx| {
                            pane.clear_highlights_in_range(page, erase_rects, box_rect, cx);
                        });
                    }
                });
            }));
            v.set_on_canvas_badge(Rc::new(move |id, window, cx| {
                let weak_canvas_badge = weak_canvas_badge.clone();
                window.defer(cx, move |_, cx| {
                    if let Some(pane) = weak_canvas_badge.upgrade() {
                        pane.update(cx, |pane, cx| {
                            if let Some(link) = pane.canvas_links_for_annotation(id).into_iter().next() {
                                cx.emit(PdfPaneEvent::OpenCanvasBacklink(link));
                            }
                        });
                    }
                });
            }));
            v.set_on_send_to_canvas(Rc::new(move |page, quote, rects, region, window, cx| {
                let weak_canvas = weak_canvas.clone();
                window.defer(cx, move |_, cx| {
                    if let Some(pane) = weak_canvas.upgrade() {
                        pane.update(cx, |pane, cx| {
                            let mapped: Vec<AnnotationRect> = region
                                .map(|r| vec![AnnotationRect { x: r.x, y: r.y, w: r.w, h: r.h }])
                                .unwrap_or_else(|| {
                                    rects
                                        .into_iter()
                                        .map(|r| AnnotationRect { x: r.x, y: r.y, w: r.w, h: r.h })
                                        .collect()
                                });
                            // Bind every PDF canvas excerpt to a real highlight so the bottom-right
                            // canvas icon appears immediately on the PDF page.
                            let ann_id = if let Some(existing) = pane.annotations.iter().find(|item| {
                                item.page == page
                                    && ((!quote.trim().is_empty()
                                        && item.quote.trim() == quote.trim())
                                        || (region.is_some()
                                            && item.region
                                                == region.map(|r| AnnotationRect {
                                                    x: r.x,
                                                    y: r.y,
                                                    w: r.w,
                                                    h: r.h,
                                                })))
                            }) {
                                existing.id
                            } else {
                                let mut created_id = 0u64;
                                let quote_cl = quote.clone();
                                let region_ann = region.map(|r| AnnotationRect {
                                    x: r.x,
                                    y: r.y,
                                    w: r.w,
                                    h: r.h,
                                });
                                let rects_ann = if region.is_some() {
                                    Vec::new()
                                } else {
                                    mapped.clone()
                                };
                                pane.save_marks(
                                    |items| {
                                        let next_id =
                                            items.iter().map(|a| a.id).max().unwrap_or(0) + 1;
                                        created_id = next_id;
                                        items.push(AnnotationItem {
                                            id: next_id,
                                            file: String::new(),
                                            page,
                                            quote: quote_cl,
                                            occurrence: 0,
                                            color: "yellow".to_string(),
                                            comment: String::new(),
                                            is_note: false,
                                            pinned: false,
                                            region: region_ann,
                                            rects: rects_ann,
                                        });
                                        Ok(())
                                    },
                                    cx,
                                );
                                created_id
                            };
                            cx.emit(PdfPaneEvent::SendToCanvas {
                                path: pane.path.clone(),
                                annotation_id: ann_id,
                                page_1based: page + 1,
                                quote,
                                rects: mapped,
                            });
                        });
                    }
                });
            }));
            v.set_highlights(highlights, cx);
            if let Some(page) = pending_jump {
                v.flash_to_page(page, cx);
            }
        });
        view
    }

    fn on_pdf_create_annotation(
        &mut self,
        page: usize,
        quote: String,
        occurrence: usize,
        rects: Vec<NormRect>,
        region: Option<NormRect>,
        color: String,
        comment_anchor: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mapped_rects: Vec<AnnotationRect> = rects
            .into_iter()
            .map(|r| AnnotationRect {
                x: r.x,
                y: r.y,
                w: r.w,
                h: r.h,
            })
            .collect();
        let region = region.map(|r| AnnotationRect { x: r.x, y: r.y, w: r.w, h: r.h });
        let mut item = AnnotationItem {
            id: 0,
            file: String::new(),
            page,
            quote,
            occurrence,
            color,
            comment: String::new(),
            is_note: comment_anchor.is_some(),
            pinned: false,
            region,
            rects: mapped_rects,
        };
        if let Some(anchor) = comment_anchor {
            if let Some(index) = annotations::pdf_mark_index(&self.annotations, &item) {
                self.open_annotation_card(self.annotations[index].id, anchor, window, cx);
            } else {
                self.new_note = Some(item);
                self.open_annotation_card(0, anchor, window, cx);
            }
        } else {
            self.save_marks(move |items| {
                if let Some(index) = annotations::pdf_mark_index(items, &item) {
                    items[index].color = item.color;
                } else {
                    item.id = items.iter().map(|mark| mark.id).max().unwrap_or(0) + 1;
                    items.push(item);
                }
                Ok(())
            }, cx);
        }
    }

    fn open_annotation_card(
        &mut self,
        id: u64,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(item) = if id == 0 { self.new_note.as_ref() } else { self.annotations.iter().find(|a| a.id == id) } {
            let comment = item.comment.clone();
            self.active_annotation = Some((id, anchor));
            self.editing_note = true;
            self.editing_drawer_annotation_id = None;
            let input = self.annotation_comment_input.clone();
            window.defer(cx, move |window, cx| {
                input.update(cx, |input, cx| {
                    input.set_value(comment, window, cx);
                    input.focus(window, cx);
                });
            });
            cx.notify();
        }
    }

    fn save_active_annotation_comment(&mut self, cx: &mut Context<Self>) {
        let Some((id, _)) = self.active_annotation else {
            return;
        };
        let comment = self.annotation_comment_input.read(cx).value().trim().to_string();
        let draft = self.new_note.clone().filter(|_| id == 0);
        if self.save_marks(move |items| {
            if let Some(mut draft) = draft {
                draft.is_note = true;
                if let Some(index) = annotations::pdf_mark_index(items, &draft) {
                    items[index].comment = comment;
                    items[index].is_note = true;
                    if items[index].color.is_empty() && !draft.color.is_empty() {
                        items[index].color = draft.color;
                    }
                } else {
                    draft.id = items.iter().map(|mark| mark.id).max().unwrap_or(0) + 1;
                    draft.comment = comment;
                    items.push(draft);
                }
            } else if let Some(item) = items.iter_mut().find(|item| item.id == id) {
                item.comment = comment;
                item.is_note = true;
            }
            Ok(())
        }, cx) {
            self.close_inline_mark(cx);
        }
    }

    fn save_drawer_comment(&mut self, id: u64, comment: String, cx: &mut Context<Self>) {
        if self.save_marks(move |items| {
            if let Some(item) = items.iter_mut().find(|item| item.id == id) {
                item.comment = comment;
                item.is_note = true;
            }
            Ok(())
        }, cx) {
            self.editing_drawer_annotation_id = None;
        }
    }

    /// Apply one edit to the latest persisted records before updating any panes.
    fn save_marks(
        &mut self,
        edit: impl FnOnce(&mut Vec<AnnotationItem>) -> Result<(), annotations::Failure>,
        cx: &mut Context<Self>,
    ) -> bool {
        let result = (|| -> Result<_, annotations::Failure> {
            let mut items = annotations::try_load_annotations(&self.path)?;
            edit(&mut items)?;
            items.retain(|item| !item.color.is_empty() || item.has_note());
            annotations::save_annotations(&self.path, &items)?;
            Ok(items)
        })();
        match result {
            Ok(items) => {
                self.annotations = items;
                self.selected_annotation_id = self.selected_annotation_id.filter(|id| self.annotations.iter().any(|item| item.id == *id));
                self.sync_highlights(cx);
                cx.emit(PdfPaneEvent::MarksSaved { path: self.path.clone(), items: self.annotations.clone() });
                cx.notify();
                true
            }
            Err(error) => {
                let message = error.0["error"]["message"].as_str().expect("annotation failure has a message");
                cx.emit(PdfPaneEvent::SaveFailed(message.to_owned()));
                false
            }
        }
    }

    fn set_annotation_color(&mut self, id: u64, color: &str, cx: &mut Context<Self>) {
        self.save_marks(|items| {
            if let Some(item) = items.iter_mut().find(|item| item.id == id) {
                item.color = color.to_string();
            }
            Ok(())
        }, cx);
        if !self.annotations.iter().any(|item| item.id == id) {
            self.close_inline_mark(cx);
        }
    }

    /// Remove a highlight mark completely (including any attached note so no
    /// invisible highlight-less note is left behind).
    fn remove_mark(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.save_marks(
            |items| {
                items.retain(|item| item.id != id);
                Ok(())
            },
            cx,
        ) {
            return;
        }
        if self.active_annotation.is_some_and(|(active_id, _)| active_id == id) {
            self.active_annotation = None;
        }
        if self.selected_annotation_id == Some(id) {
            self.selected_annotation_id = None;
        }
        if self.editing_drawer_annotation_id == Some(id) {
            self.editing_drawer_annotation_id = None;
        }
        self.sync_highlights(cx);
        cx.notify();
    }

    /// Partially trim, split, or remove highlights overlapping `erase_rects` on `page`.
    fn clear_highlights_in_range(
        &mut self,
        page: usize,
        erase_rects: Vec<NormRect>,
        box_rect: Option<NormRect>,
        cx: &mut Context<Self>,
    ) {
        if erase_rects.is_empty() && box_rect.is_none() {
            return;
        }
        let overlaps_rect = |a: AnnotationRect, b: NormRect| -> bool {
            let ox = (a.x + a.w).min(b.right()) - a.x.max(b.x);
            let oy = (a.y + a.h).min(b.bottom()) - a.y.max(b.y);
            ox > 0.0005 && oy > 0.0005
        };

        // Precompute text-run subtraction using the active PdfView's page text.
        let mut updates: Vec<(u64, Vec<gpui_pdf::Selection>)> = Vec::new();
        let mut remove_ids: Vec<u64> = Vec::new();
        if let Some(view) = self.view.clone() {
            let view_ref = view.read(cx);
            for item in self.annotations.iter().filter(|a| a.page == page) {
                if let Some(reg) = item.region
                    && item.quote.trim().is_empty()
                {
                    let hit = box_rect.is_some_and(|b| overlaps_rect(reg, b))
                        || erase_rects.iter().any(|&er| overlaps_rect(reg, er));
                    if hit {
                        remove_ids.push(item.id);
                    }
                    continue;
                }
                let item_rects: Vec<NormRect> = item
                    .rects
                    .iter()
                    .map(|r| NormRect { x: r.x, y: r.y, w: r.w, h: r.h })
                    .collect();
                if let Some(remaining) = view_ref.subtract_highlight_range(
                    page,
                    &item.quote,
                    item.occurrence,
                    &item_rects,
                    &erase_rects,
                ) {
                    if remaining.is_empty() {
                        remove_ids.push(item.id);
                    } else {
                        updates.push((item.id, remaining));
                    }
                }
            }
        }
        if remove_ids.is_empty() && updates.is_empty() {
            return;
        }

        let active_removed = self
            .active_annotation
            .is_some_and(|(aid, _)| remove_ids.contains(&aid));
        if self.save_marks(
            move |items| {
                items.retain(|item| !remove_ids.contains(&item.id));
                let mut next_id = items.iter().map(|m| m.id).max().unwrap_or(0) + 1;
                let mut extras: Vec<AnnotationItem> = Vec::new();
                for (id, segments) in updates {
                    if let Some(existing) = items.iter_mut().find(|item| item.id == id) {
                        let mut iter = segments.into_iter();
                        if let Some(first) = iter.next() {
                            existing.quote = first.quote;
                            existing.occurrence = first.occurrence;
                            existing.region = None;
                            existing.rects = first
                                .rects
                                .into_iter()
                                .map(|r| AnnotationRect { x: r.x, y: r.y, w: r.w, h: r.h })
                                .collect();
                        }
                        let file = existing.file.clone();
                        let color = existing.color.clone();
                        for seg in iter {
                            extras.push(AnnotationItem {
                                id: next_id,
                                file: file.clone(),
                                page,
                                quote: seg.quote,
                                occurrence: seg.occurrence,
                                color: color.clone(),
                                comment: String::new(),
                                is_note: false,
                                pinned: false,
                                region: None,
                                rects: seg
                                    .rects
                                    .into_iter()
                                    .map(|r| AnnotationRect { x: r.x, y: r.y, w: r.w, h: r.h })
                                    .collect(),
                            });
                            next_id += 1;
                        }
                    }
                }
                items.extend(extras);
                Ok(())
            },
            cx,
        ) && active_removed
        {
            self.close_inline_mark(cx);
        }
    }

    fn close_inline_mark(&mut self, cx: &mut Context<Self>) {
        self.active_annotation = None;
        self.new_note = None;
        self.selected_annotation_id = None;
        self.sync_highlights(cx);
        cx.notify();
    }

    pub fn set_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.annotations = annotations::load_annotations(&self.path);
            self.view = Some(self.open_view(window, cx));
        } else {
            self.active_annotation = None;
            self.new_note = None;
            self.editing_drawer_annotation_id = None;
            self.translate.dismiss();
            if let Some(view) = self.view.take() {
                view.update(cx, |view, cx| view.release(window, cx));
            }
        }
    }

    pub fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.view.take() {
            view.update(cx, |view, cx| view.release(window, cx));
        }
    }

    pub fn refresh_locale(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.annotation_comment_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::media::PDF_ANN_PLACEHOLDER.get(), window, cx);
        });
        self.drawer_comment_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::media::PDF_ANN_PLACEHOLDER.get(), window, cx);
        });
    }

    fn render_active_annotation_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (id, anchor) = self.active_annotation?;
        let item = if id == 0 {
            self.new_note.as_ref()
        } else {
            self.annotations.iter().find(|item| item.id == id)
        }?;
        let palette = crate::theme::palette();
        let quote_preview = if item.quote.trim().is_empty() {
            crate::i18n::media::PDF_ANN_REGION_LABEL.get().to_string()
        } else {
            format!("“{}”", item.quote.trim())
        };

        let swatches = HIGHLIGHT_COLORS.iter().enumerate().map(|(index, (color, _, hex))| {
            let selected = item.color == *color;
            div()
                .id(("pdf-mark-color", index))
                .size(px(16.))
                .rounded(px(8.))
                .bg(gpui_kit::rgb(*hex))
                .border_2()
                .border_color(if selected {
                    gpui_kit::rgb(palette.text)
                } else {
                    palette.elevated_surface()
                })
                .hover(move |s| s.border_color(gpui_kit::rgb(palette.text)))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if id == 0 {
                        if let Some(draft) = &mut this.new_note {
                            draft.color = (*color).to_string();
                            cx.notify();
                        }
                    } else {
                        this.set_annotation_color(id, color, cx);
                    }
                }))
        });

        let top_bar = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(div().flex().items_center().gap_1p5().children(swatches))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .when(id != 0, |actions| {
                        let drag_payload = self.annotations.iter().find(|item| item.id == id).map(|item| {
                            let rects: Vec<crate::canvas::anchor::NormalizedRect> = item
                                .region
                                .map(|r| vec![crate::canvas::anchor::NormalizedRect {
                                    x: r.x,
                                    y: r.y,
                                    w: r.w,
                                    h: r.h,
                                }])
                                .unwrap_or_else(|| {
                                    item.rects
                                        .iter()
                                        .map(|r| crate::canvas::anchor::NormalizedRect {
                                            x: r.x,
                                            y: r.y,
                                            w: r.w,
                                            h: r.h,
                                        })
                                        .collect()
                                });
                            crate::canvas::CanvasExcerptDrag {
                                source_full_path: self.path.clone(),
                                anchor: crate::canvas::KnowledgeAnchor::PdfAnnotation {
                                    path: self.path.to_string_lossy().into_owned(),
                                    annotation_id: item.id,
                                    page: item.page + 1,
                                    quote: item.quote.clone(),
                                    rects,
                                },
                                preview: if item.quote.trim().is_empty() {
                                    crate::i18n::canvas::pdf_page_annotation_preview(item.page + 1)
                                } else {
                                    item.quote.clone()
                                },
                                color: (!item.color.is_empty()).then(|| item.color.clone()),
                            }
                        });
                        actions
                            .child(
                                ui::control_sized("pdf-mark-canvas", IconName::LayoutGrid, 24., 13.5)
                                    .tooltip(|window, cx| {
                                        ui::tooltip("发送到画布（支持直接拖入画布）", window, cx)
                                    })
                                    .when_some(drag_payload, |btn, drag| {
                                        btn.on_drag(drag, |drag, _, _, cx| {
                                            cx.new(|_| crate::canvas::CanvasExcerptDragView::new(drag))
                                        })
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let payload = this.annotations.iter().find(|item| item.id == id).map(|item| {
                                            (
                                                this.path.clone(),
                                                item.page + 1,
                                                item.quote.clone(),
                                                item.region
                                                    .map_or_else(|| item.rects.clone(), |region| vec![region]),
                                            )
                                        });
                                        this.close_inline_mark(cx);
                                        if let Some((path, page_1based, quote, rects)) = payload {
                                            cx.emit(PdfPaneEvent::SendToCanvas {
                                                path,
                                                annotation_id: id,
                                                page_1based,
                                                quote,
                                                rects,
                                            });
                                        }
                                    })),
                            )
                            .child(
                                ui::control_sized("pdf-mark-clear", IconName::Trash, 24., 13.5)
                                    .hover(move |s| {
                                        s.bg(palette.danger_surface())
                                            .text_color(gpui_kit::rgb(palette.danger))
                                    })
                                    .tooltip(|window, cx| {
                                        ui::tooltip(
                                            crate::i18n::media::PDF_CLEAR_HIGHLIGHT.get(),
                                            window,
                                            cx,
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_mark(id, cx);
                                    })),
                            )
                    })
                    .child(
                        ui::control_sized("pdf-mark-close", IconName::Close, 24., 13.5)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_inline_mark(cx);
                                this.annotation_list_focus.focus(window, cx);
                            })),
                    ),
            );

        let mut card = ui::popover_card("pdf-mark-card")
            .w(px(308.))
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(top_bar)
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(gpui_kit::rgb(palette.muted))
                    .truncate()
                    .child(quote_preview),
            );

        if self.editing_note {
            card = card
                .child(
                    ui::TextAreaField::new(&self.annotation_comment_input)
                        .h(px(76.))
                        .text_size(px(12.5)),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .child(
                            ui::button_primary(
                                "pdf-note-save",
                                crate::i18n::markdown::SAVE_ANNOTATION.get(),
                            )
                            .text_size(px(12.))
                            .min_h(px(26.))
                            .px(px(10.))
                            .py(px(3.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_active_annotation_comment(cx);
                                if this.active_annotation.is_none() {
                                    this.annotation_list_focus.focus(window, cx);
                                }
                            })),
                        ),
                );
        } else {
            let has_comment = !item.comment.trim().is_empty();
            if has_comment {
                card = card.child(
                    div()
                        .id(("pdf-pop-md-wrap", id as usize))
                        .w_full()
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.click_count() >= 2 {
                                this.open_annotation_card(id, anchor, window, cx);
                            }
                        }))
                        .child(annotations::ui::render_markdown_comment(
                            ("pdf-pop-md", id as usize),
                            &item.comment,
                            self.md_extensions.clone(),
                            cx,
                        )),
                );
            }
            card = card.child(
                div()
                    .pt_1p5()
                    .border_t_1()
                    .border_color(palette.divider())
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        ui::button("pdf-note-edit", "")
                            .gap_1()
                            .text_size(px(12.))
                            .min_h(px(26.))
                            .px(px(8.))
                            .py(px(3.))
                            .child(
                                ui::icon(if has_comment {
                                    IconName::PencilLine
                                } else {
                                    IconName::MessageSquarePlus
                                })
                                .size(px(13.)),
                            )
                            .child(if has_comment {
                                crate::i18n::common::EDIT.get()
                            } else {
                                crate::i18n::media::PDF_ADD_NOTE.get()
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_annotation_card(id, anchor, window, cx);
                            })),
                    ),
            );
        }

        Some(
            deferred(
                anchored()
                    .position(anchor + point(px(8.), px(8.)))
                    .child(ui::popover_enter(
                        card,
                        ("pdf-ann-pop", id as usize),
                        ui::PopoverDirection::Down,
                    )),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    fn render_annotations_drawer_slot(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ann_open = self.annotations_drawer_open;
        let ann_progress = ui::sample_drawer(
            ("pdf-annotations-drawer-motion", cx.entity_id().as_u64() as usize),
            ann_open,
            200,
            window,
            cx,
        );
        let ann_rendered = ann_open || ann_progress > 0.001;
        let drawer_width = self.annotations_drawer_width.clamp(180., 700.);
        let drag_pane = cx.entity();
        ann_rendered.then(|| {
            ui::horizontal_drawer(
                ui::DrawerSide::Right,
                ann_open,
                ann_progress,
                drawer_width,
                self.render_annotations_drawer(cx),
            )
            .when(ann_open && ann_progress >= 0.999, |drawer| {
                drawer.child(
                    resize_handle("pdf-annotations-resize", Axis::Horizontal)
                        .inside(HandleEdge::Leading)
                        .on_drag(PdfAnnotationsResizeDrag, move |_, _, window, cx| {
                            let start_x = f32::from(window.mouse_position().x);
                            drag_pane.update(cx, |pane, _| {
                                pane.annotations_drawer_drag = Some((
                                    start_x,
                                    pane.annotations_drawer_width.clamp(180., 700.),
                                ));
                            });
                            cx.new(|_| PdfAnnotationsResizeDrag)
                        }),
                )
            })
            .into_any_element()
        })
    }

    fn render_annotations_drawer(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = crate::theme::palette();
        let pdf_annotations: Vec<&AnnotationItem> = self
            .annotations
            .iter()
            .filter(|item| item.has_note())
            .collect();

        // Group annotations by page (ascending), matching PdfCraft's clean threaded review list.
        let mut by_page: std::collections::BTreeMap<usize, Vec<(usize, &AnnotationItem)>> =
            std::collections::BTreeMap::new();
        for (idx, item) in pdf_annotations.iter().enumerate() {
            by_page.entry(item.page).or_default().push((idx, *item));
        }

        let groups = by_page.into_iter().map(|(page, items)| {
            let group_count = items.len();
            let rows = items.into_iter().map(|(idx, item)| {
                let id = item.id;
                let quote = if item.quote.is_empty() {
                    crate::i18n::media::PDF_ANN_REGION_LABEL.get().to_string()
                } else {
                    item.quote.clone()
                };
                let comment = item.comment.clone();
                let color = item.color.clone();
                let is_selected = self.selected_annotation_id == Some(id);
                let is_editing = self.editing_drawer_annotation_id == Some(id);

                let drawer_swatches =
                    HIGHLIGHT_COLORS
                        .iter()
                        .enumerate()
                        .map(|(sidx, (cname, _label, hex))| {
                            let active = color == *cname;
                            let next_color = *cname;
                            div()
                                .id(("pdf-drawer-ann-color", id as usize * 10 + sidx))
                                .w(px(14.))
                                .h(px(14.))
                                .rounded(px(7.))
                                .bg(gpui_kit::rgb(*hex))
                                .border_1()
                                .border_color(if active {
                                    gpui_kit::rgb(palette.text)
                                } else {
                                    palette.card_border()
                                })
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_annotation_color(id, next_color, cx);
                                }))
                        });

                let drag_rects: Vec<crate::canvas::anchor::NormalizedRect> = item
                    .region
                    .map(|r| vec![crate::canvas::anchor::NormalizedRect {
                        x: r.x,
                        y: r.y,
                        w: r.w,
                        h: r.h,
                    }])
                    .unwrap_or_else(|| {
                        item.rects
                            .iter()
                            .map(|r| crate::canvas::anchor::NormalizedRect {
                                x: r.x,
                                y: r.y,
                                w: r.w,
                                h: r.h,
                            })
                            .collect()
                    });
                let drawer_drag = crate::canvas::CanvasExcerptDrag {
                    source_full_path: self.path.clone(),
                    anchor: crate::canvas::KnowledgeAnchor::PdfAnnotation {
                        path: self.path.to_string_lossy().into_owned(),
                        annotation_id: id,
                        page: page + 1,
                        quote: item.quote.clone(),
                        rects: drag_rects,
                    },
                    preview: quote.clone(),
                    color: (!color.is_empty()).then(|| color.clone()),
                };

                annotations::ui::drawer_row(("pdf-ann-item", idx), is_selected, is_editing, palette)
                    .when(!is_editing, |row| {
                        row.on_drag(drawer_drag, |drag, _, _, cx| {
                            cx.new(|_| crate::canvas::CanvasExcerptDragView::new(drag))
                        })
                    })
                    .on_click(cx.listener({
                        let comment_for_click = comment.clone();
                        move |this, event: &ClickEvent, window, cx| {
                            if let Some(view) = &this.view {
                                view.update(cx, |v, cx| v.reveal_highlight(page, id, cx));
                            }
                            this.active_annotation = None;
                            this.new_note = None;
                            this.selected_annotation_id = Some(id);
                            this.sync_highlights(cx);
                            if event.click_count() >= 2 {
                                this.editing_drawer_annotation_id = Some(id);
                                let comment = comment_for_click.clone();
                                let input = this.drawer_comment_input.clone();
                                window.defer(cx, move |window, cx| {
                                    input.update(cx, |input, cx| {
                                        input.set_value(comment, window, cx);
                                        input.focus(window, cx);
                                    });
                                });
                            } else if this.editing_drawer_annotation_id != Some(id) {
                                this.editing_drawer_annotation_id = None;
                                this.annotation_list_focus.focus(window, cx);
                            }
                            cx.notify();
                        }
                    }))
                    .child(annotations::ui::color_dot(&color, palette))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_size(px(11.5))
                                            .text_color(gpui_kit::rgb(palette.muted))
                                            .truncate()
                                            .child(quote),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_0p5()
                                            .flex_shrink_0()
                                            .child(
                                                ui::control_sized(
                                                    ("pdf-ann-edit", idx),
                                                    IconName::PencilLine,
                                                    22.,
                                                    12.,
                                                )
                                                .tooltip(|window, cx| {
                                                    ui::tooltip(
                                                        crate::i18n::common::EDIT.get(),
                                                        window,
                                                        cx,
                                                    )
                                                })
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation();
                                                })
                                                .on_click(cx.listener({
                                                    let comment_for_edit = comment.clone();
                                                    move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.active_annotation = None;
                                                        this.new_note = None;
                                                        this.selected_annotation_id = Some(id);
                                                        this.editing_drawer_annotation_id = Some(id);
                                                        let comment = comment_for_edit.clone();
                                                        let input = this.drawer_comment_input.clone();
                                                        window.defer(cx, move |window, cx| {
                                                            input.update(cx, |input, cx| {
                                                                input.set_value(comment, window, cx);
                                                                input.focus(window, cx);
                                                            });
                                                        });
                                                        cx.notify();
                                                    }
                                                })),
                                            )
                                            .child(
                                                ui::control_sized(
                                                    ("pdf-ann-del", idx),
                                                    IconName::Trash,
                                                    22.,
                                                    12.,
                                                )
                                                .hover(move |s| {
                                                    s.bg(palette.danger_surface())
                                                        .text_color(gpui_kit::rgb(palette.danger))
                                                })
                                                .tooltip(|window, cx| {
                                                    ui::tooltip(
                                                        crate::i18n::media::PDF_DELETE_NOTE.get(),
                                                        window,
                                                        cx,
                                                    )
                                                })
                                                .on_click(cx.listener(move |this, _, _window, cx| {
                                                    cx.stop_propagation();
                                                    this.remove_mark(id, cx);
                                                })),
                                            ),
                                    ),
                            )
                            .when(is_editing, |col| {
                                col.child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        .gap(px(6.))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_key_down(cx.listener(
                                            |this, ev: &KeyDownEvent, window, cx| {
                                                if ev.keystroke.key == "escape" {
                                                    this.editing_drawer_annotation_id = None;
                                                    this.annotation_list_focus.focus(window, cx);
                                                    cx.stop_propagation();
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                        .child(annotations::ui::inline_textarea(
                                            &self.drawer_comment_input,
                                            palette,
                                        ))
                                        .child(
                                            div()
                                                .pt(px(6.))
                                                .border_t_1()
                                                .border_color(palette.subtle_border())
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .children(drawer_swatches),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .child(
                                                            ui::button(
                                                                "cancel-pdf-drawer-ann",
                                                                crate::i18n::common::CANCEL.get(),
                                                            )
                                                            .text_size(px(12.))
                                                            .min_h(px(24.))
                                                            .px(px(8.))
                                                            .py(px(2.))
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.editing_drawer_annotation_id =
                                                                        None;
                                                                    this.annotation_list_focus
                                                                        .focus(window, cx);
                                                                    cx.notify();
                                                                },
                                                            )),
                                                        )
                                                        .child(
                                                            ui::button_primary(
                                                                "save-pdf-drawer-ann",
                                                                crate::i18n::common::SAVE.get(),
                                                            )
                                                            .text_size(px(12.))
                                                            .min_h(px(24.))
                                                            .px(px(8.))
                                                            .py(px(2.))
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    let next_comment = this
                                                                        .drawer_comment_input
                                                                        .read(cx)
                                                                        .value()
                                                                        .trim()
                                                                        .to_string();
                                                                    this.save_drawer_comment(
                                                                        id,
                                                                        next_comment,
                                                                        cx,
                                                                    );
                                                                    if this
                                                                        .editing_drawer_annotation_id
                                                                        .is_none()
                                                                    {
                                                                        this.annotation_list_focus
                                                                            .focus(window, cx);
                                                                    }
                                                                },
                                                            )),
                                                        ),
                                                ),
                                        ),
                                )
                            })
                            .when(!is_editing && !comment.is_empty(), |col| {
                                col.child(annotations::ui::render_markdown_comment(
                                    ("pdf-drawer-md", id as usize),
                                    &comment,
                                    self.md_extensions.clone(),
                                    cx,
                                ))
                            }),
                    )
            });

            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .w_full()
                        .px(px(10.))
                        .pt(px(8.))
                        .pb(px(4.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_semibold()
                                .text_color(gpui_kit::rgb(palette.muted))
                                .child(format!("第 {} 页", page + 1)),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(gpui_kit::rgb(palette.muted))
                                .child(group_count.to_string()),
                        ),
                )
                .children(rows)
        });

        div()
            .id("pdf-annotations-drawer")
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .bg(gpui_kit::rgb(palette.background))
            .border_l_1()
            .border_color(palette.subtle_border())
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .h(px(38.))
                    .flex_shrink_0()
                    .px_3()
                    .border_b_1()
                    .border_color(palette.subtle_border())
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_semibold()
                            .text_color(gpui_kit::rgb(palette.text))
                            .child(crate::i18n::media::pdf_ann_count(pdf_annotations.len())),
                    )
                    .child(
                        ui::control("pdf-ann-drawer-close", IconName::Close).on_click(cx.listener(
                            |this, _, _window, cx| {
                                this.annotations_drawer_open = false;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("pdf-ann-drawer-list")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.annotation_list_scroll)
                            .px(px(6.))
                            .pb_3()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .when(pdf_annotations.is_empty(), |list| {
                                list.child(
                                    div()
                                        .w_full()
                                        .py_8()
                                        .px_3()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap_2()
                                        .text_center()
                                        .child(
                                            ui::icon(IconName::MessageSquareText)
                                                .size(px(22.))
                                                .text_color(gpui_kit::rgb(palette.muted)),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(gpui_kit::rgb(palette.muted))
                                                .child(crate::i18n::media::PDF_ANN_EMPTY.get()),
                                        ),
                                )
                            })
                            .children(groups),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(ui::scrollbar_vertical(&self.annotation_list_scroll)),
                    ),
            )
            .into_any_element()
    }
}

impl Render for PdfPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = crate::theme::palette();
        let viewer = div()
            .flex()
            .relative()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .bg(gpui_kit::rgb(palette.background))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .when_some(self.view.clone(), |area, view| area.child(view))
                    .children(self.render_active_annotation_popover(cx))
                    .children(self.translate.render(
                        "pdf-translate",
                        None,
                        None,
                        None,
                        cx,
                        |this| &mut this.translate,
                    )),
            );
        let drawer = self.render_annotations_drawer_slot(window, cx);
        let content = div()
            .id("pdf-annotations-layout")
            .relative()
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .on_drag_move(cx.listener(
                |pane, event: &DragMoveEvent<PdfAnnotationsResizeDrag>, _, cx| {
                    let Some((start_x, start_w)) = pane.annotations_drawer_drag else {
                        return;
                    };
                    let delta = f32::from(event.event.position.x) - start_x;
                    let next_w = (start_w - delta).clamp(180., 700.).round();
                    if (pane.annotations_drawer_width - next_w).abs() >= 1.0 {
                        pane.annotations_drawer_width = next_w;
                        cx.notify();
                    }
                },
            ))
            .child(div().flex_1().min_w_0().h_full().child(viewer))
            .children(drawer);
        div().size_full().track_focus(&self.annotation_list_focus)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.translate.is_hovered() {
                    return;
                }
                if this.active_annotation.is_some() {
                    this.close_inline_mark(cx);
                }
                if this.translate.is_open() {
                    this.translate.dismiss();
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|this, _, _, cx| {
                if this.active_annotation.is_some() && !this.editing_note {
                    this.close_inline_mark(cx);
                }
                if this.translate.is_open() {
                    this.translate.dismiss();
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    if this.active_annotation.is_some() {
                        this.close_inline_mark(cx);
                        this.annotation_list_focus.focus(window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if this.translate.is_open() {
                        this.translate.dismiss();
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                }
                let primary_mod = if cfg!(target_os = "macos") {
                    event.keystroke.modifiers.platform
                } else {
                    event.keystroke.modifiers.control
                };
                if primary_mod
                    && event.keystroke.modifiers.shift
                    && event.keystroke.key.eq_ignore_ascii_case("h")
                    && !this.editing_note
                    && this.editing_drawer_annotation_id.is_none()
                {
                    if let Some((id, _)) = this.active_annotation
                        && id != 0
                    {
                        this.remove_mark(id, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if let Some(view) = this.view.clone() {
                        let handled =
                            view.update(cx, |v, cx| v.toggle_highlight_selection(window, cx));
                        if handled {
                            cx.stop_propagation();
                            return;
                        }
                    }
                }
                // The comment input has its own focus, so deletion keys there still edit text.
                if matches!(event.keystroke.key.as_str(), "delete" | "backspace")
                    && this.editing_drawer_annotation_id.is_none()
                    && this.annotation_list_focus.is_focused(window)
                {
                    if let Some(id) = this.selected_annotation_id {
                        this.remove_mark(id, cx);
                        cx.stop_propagation();
                    }
                }
            }))
            .child(content)
    }
}
