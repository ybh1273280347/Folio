//! PDF lifetime follows the visible workspace pane; the GPUI viewer owns page
//! virtualization, off-thread rendering, zoom anchoring, fit-to-viewport,
//! Chrome-style fluorescent highlights, and box-selection of effective content.
use crate::{
    annotations::{self, AnnotationItem, AnnotationRect, HIGHLIGHT_COLORS},
    math::{MathDisplaySize, MathReady, MathRenderer},
    ocr::{OcrEvent, OcrPopover},
    ui::{self, FolioTooltipExt as _},
};
use gpui::{MouseButton, Subscription};
use gpui_kit::assets::IconName;
use gpui_kit::base::{StyledExt, text::MarkdownExtensions};
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use folio_pdf::{NormRect, Selection};
use folio_pdf_viewer::{Highlight, PdfEvent, PdfStrings, PdfStyle, PdfView, QuestionMark};
use std::path::PathBuf;

pub enum PdfPaneEvent {
    EditModeChanged,
    TextSaved(PathBuf),
    AskAi(crate::ai::Question, Point<Pixels>),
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
    DoubleClicked {
        page: usize,
        x_pt: f64,
        y_pt: f64,
    },
}
impl EventEmitter<PdfPaneEvent> for PdfPane {}

pub struct PdfPane {
    path: PathBuf,
    view: Option<Entity<PdfView>>,
    questions: std::rc::Rc<Vec<crate::ai::Question>>,
    view_subscription: Option<Subscription>,
    visible: bool,
    default_two_page: bool,
    annotations: Vec<AnnotationItem>,
    bookmarks: std::collections::BTreeSet<usize>,
    canvas_backlinks: Vec<crate::canvas::CanvasBacklink>,
    active_annotation: Option<(u64, Point<Pixels>)>,
    editing_note: bool,
    new_note: Option<AnnotationItem>,
    selected_annotation_id: Option<u64>,
    editing_drawer_annotation_id: Option<u64>,
    annotation_list_focus: FocusHandle,
    annotation_list_scroll: ScrollHandle,
    drawer_heights: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<u64, f32>>>,
    drawer_comments: std::collections::HashMap<u64, SharedString>,
    drawer_style: Option<gpui_kit::base::text::TextViewStyle>,
    drag_row: Option<u64>,
    annotation_comment_input: Entity<TextareaState>,
    drawer_comment_input: Entity<TextareaState>,
    password_input: Entity<gpui_kit::component::input::InputState>,
    pending_jump_page: Option<usize>,
    pending_synctex: Option<(usize, Vec<(f64, f64, f64, f64)>)>,
    translate: crate::translate::TranslatePopover,
    ocr: Option<Entity<OcrPopover>>,
    _math: Entity<MathRenderer>,
    md_extensions: MarkdownExtensions,
    _subscriptions: Vec<Subscription>,
}

fn pdf_style() -> PdfStyle {
    let p = crate::theme::palette();
    PdfStyle {
        bg: gpui_kit::rgb(p.background).into(),
        canvas_bg: p.island_canvas().into(),
        border: p.subtle_border().into(),
        divider: p.subtle_divider().into(),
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
}

fn pdf_strings() -> PdfStrings {
    use crate::i18n::media::*;
    PdfStrings {
        search_placeholder: PDF_SEARCH_PLACEHOLDER.get(),
        searching: PDF_SEARCHING.get(),
        highlight: PDF_HIGHLIGHT.get(),
        highlighter: PDF_HIGHLIGHTER.get(),
        clear: PDF_CLEAR.get(),
        add_note: PDF_ADD_NOTE.get(),
        copy: PDF_COPY.get(),
        save_text: PDF_SAVE_TEXT.get(),
        cancel_edit: crate::i18n::common::CANCEL.get(),
        translate: TRANSLATE_TITLE.get(),
        recognize: OCR_TITLE.get(),
        ask_ai: PDF_ASK_AI.get(),
        send_to_canvas: PDF_SEND_TO_CANVAS.get(),
        add_bookmark: PDF_ADD_BOOKMARK.get(),
        remove_bookmark: PDF_REMOVE_BOOKMARK.get(),
        bookmark_page: PDF_BOOKMARK_PAGE.get(),
        unbookmark_page: PDF_UNBOOKMARK_PAGE.get(),
        prev_page: PDF_PREV_PAGE.get(),
        next_page: PDF_NEXT_PAGE.get(),
        page_jump_tip: PDF_PAGE_JUMP_TIP.get(),
        zoom_out: PDF_ZOOM_OUT.get(),
        fit_page: PDF_FIT_PAGE.get(),
        two_page: PDF_TWO_PAGE.get(),
        continuous: PDF_CONTINUOUS.get(),
        zoom_in: PDF_ZOOM_IN.get(),
        actual_size: PDF_ACTUAL_SIZE.get(),
        prev_match: PDF_PREV_MATCH.get(),
        next_match: PDF_NEXT_MATCH.get(),
        close_find: PDF_CLOSE_FIND.get(),
        scroll_top: PDF_SCROLL_TOP.get(),
        scroll_bottom: PDF_SCROLL_BOTTOM.get(),
        no_outline: PDF_NO_OUTLINE.get(),
        no_bookmarks: PDF_NO_BOOKMARKS.get(),
        all_pages: PDF_TAB_ALL_PAGES.get(),
        bookmarks: PDF_TAB_BOOKMARKS.get(),
        outline: PDF_TAB_OUTLINE.get(),
        annotations: PDF_TAB_ANNOTATIONS.get(),
        annotations_count: pdf_ann_count,
        open_failed: PDF_OPEN_FAILED.get(),
        loading: PDF_LOADING.get(),
        page_number: pdf_page_number,
        err_read: pdf_err_read,
        err_open: pdf_err_open,
    }
}

impl PdfPane {
    fn dismiss_selection_result(&mut self, cx: &mut Context<Self>) -> bool {
        if self.ocr.take().is_none() && !self.translate.is_open() {
            return false;
        }
        if self.translate.is_open() {
            self.translate.dismiss();
        }
        cx.notify();
        true
    }

    pub fn path(&self) -> &std::path::Path { &self.path }

    pub(crate) fn set_questions(&mut self, questions: std::rc::Rc<Vec<crate::ai::Question>>, cx: &mut Context<Self>) {
        self.questions = questions;
        if let Some(view) = &self.view {
            view.update(cx, |v, cx| v.set_questions(self.question_marks(), cx));
        }
    }

    fn ask_selection(
        &self,
        text: &str,
        page: usize,
        rects: Vec<folio_pdf::NormRect>,
        anchor: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let mut question = crate::ai::Question::new(text.to_owned(), crate::ai::QuestionSource::Pdf {
            path: self.path.clone(), page,
        });
        question.rects = rects;
        cx.emit(PdfPaneEvent::AskAi(question, anchor));
    }

    fn question_marks(&self) -> Vec<QuestionMark> {
        self.questions.iter().enumerate().filter_map(|(index, question)| {
            match &question.source {
                crate::ai::QuestionSource::Pdf { path, page } if path == &self.path => {
                    Some(QuestionMark { index, page: *page, rects: question.rects.clone() })
                }
                _ => None,
            }
        }).collect()
    }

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

    pub fn is_editing_text(&self, cx: &App) -> bool {
        self.view.as_ref().is_some_and(|v| v.read(cx).is_editing_text())
    }

    pub fn toggle_text_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.view.clone() {
            self.dismiss_selection_result(cx);
            self.close_inline_mark(cx);
            view.update(cx, |v, cx| v.toggle_text_edit(window, cx));
        }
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

    pub fn flash_synctex_rects(
        &mut self,
        page_1based: usize,
        rects_pt: Vec<(f64, f64, f64, f64)>,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = &self.view {
            view.update(cx, |v, cx| v.flash_synctex_rects(page_1based, rects_pt, cx));
        } else {
            self.pending_synctex = Some((page_1based, rects_pt));
        }
    }

    /// Reload updated PDF bytes in place while preserving scroll offset and zoom level.
    pub fn reload_from_disk(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(view) = &self.view else {
            return false;
        };
        let Ok(bytes) = std::fs::read(&self.path) else {
            return false;
        };
        view.update(cx, |v, cx| v.replace_bytes(bytes, cx));
        true
    }

    pub fn sync_annotations(&mut self, items: &[AnnotationItem], cx: &mut Context<Self>) {
        // Close inputs whose record changed so stale text cannot overwrite a tool edit.
        let unchanged = |id: &u64| items.iter().find(|item| item.id == *id)
            .is_some_and(|item| self.annotations.iter().any(|old| old == item));
        self.active_annotation = self.active_annotation.filter(|(id, _)| *id == 0 || unchanged(id));
        self.editing_drawer_annotation_id = self.editing_drawer_annotation_id.filter(unchanged);
        self.selected_annotation_id = self.selected_annotation_id.filter(|id| items.iter().any(|item| item.id == *id));
        self.annotations = items.to_vec();
        self.drawer_comments.clear();
        self.sync_highlights(cx);
        cx.notify();
    }
    pub fn new(
        path: PathBuf,
        math: Entity<MathRenderer>,
        default_two_page: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let annotations = annotations::load_annotations(&path);
        let bookmarks = annotations::load_pdf_bookmarks(&path).into_iter().collect();
        let md_extensions = crate::markdown::extensions::preview_markdown_extensions(
            &math,
            MathDisplaySize::Ai,
            cx,
        );
        let math_sub = cx.subscribe(&math, |this, _, event: &MathReady, cx| {
            if matches!(event, MathReady::Ready) {
                this.sync_annotations_sidebar(cx);
                cx.notify();
            }
        });
        let annotation_comment_input = cx.new(|cx| {
            TextareaState::new(window, cx)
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
        let password_input = cx.new(|cx| {
            gpui_kit::component::input::InputState::new(window, cx)
                .placeholder(crate::i18n::media::PDF_PASSWORD_OPEN.get())
                .masked(true)
        });
        let password_sub = cx.subscribe_in(
            &password_input,
            window,
            |this, state, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let pw = state.read(cx).value().to_string();
                    if let Some(view) = &this.view {
                        view.update(cx, |v, cx| v.unlock(pw, cx));
                    }
                }
            },
        );
        let theme_sub = cx.observe_global::<gpui_kit::base::Theme>(|this, cx| {
            this.drawer_style = None;
            this.sync_annotations_sidebar(cx);
        });
        let mut this = Self {
            path,
            view: None,
            questions: Default::default(),
            view_subscription: None,
            visible: true,
            default_two_page,
            annotations,
            bookmarks,
            canvas_backlinks: Vec::new(),
            active_annotation: None,
            editing_note: false,
            new_note: None,
            selected_annotation_id: None,
            editing_drawer_annotation_id: None,
            annotation_list_focus: cx.focus_handle(),
            annotation_list_scroll: ScrollHandle::new(),
            drawer_heights: Default::default(),
            drawer_comments: Default::default(),
            drawer_style: None,
            drag_row: None,
            annotation_comment_input,
            drawer_comment_input,
            password_input,
            pending_jump_page: None,
            pending_synctex: None,
            translate: crate::translate::TranslatePopover::default(),
            ocr: None,
            _math: math,
            md_extensions,
            _subscriptions: vec![sub, drawer_sub, math_sub, password_sub, theme_sub],
        };
        this.mount_view(window, cx);
        this
    }

    pub fn set_default_two_page(&mut self, enabled: bool) {
        self.default_two_page = enabled;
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
        mut links: Vec<crate::canvas::CanvasBacklink>,
        cx: &mut Context<Self>,
    ) {
        links.retain(|link| link.anchor_ref.starts_with("pdf_ann:"));
        if self.canvas_backlinks == links {
            return;
        }
        self.canvas_backlinks = links;
        self.sync_highlights(cx);
        cx.notify();
    }

    fn canvas_excerpt_drag(&self, item: &AnnotationItem) -> crate::canvas::CanvasExcerptDrag {
        let page = item.page + 1;
        let to_rect = |r: &AnnotationRect| crate::canvas::anchor::NormalizedRect {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        };
        let rects = item.region.map_or_else(
            || item.rects.iter().map(to_rect).collect(),
            |region| vec![to_rect(&region)],
        );
        crate::canvas::CanvasExcerptDrag {
            source_full_path: self.path.clone(),
            anchor: crate::canvas::KnowledgeAnchor::PdfAnnotation {
                path: self.path.to_string_lossy().into_owned(),
                annotation_id: item.id,
                page,
                quote: item.quote.clone(),
                rects,
            },
            preview: if item.quote.trim().is_empty() {
                crate::i18n::canvas::pdf_page_annotation_preview(page)
            } else {
                item.quote.clone()
            },
        }
    }

    fn build_highlights(&self) -> Vec<Highlight> {
        let linked_ids: std::collections::HashSet<u64> = self.canvas_backlinks.iter()
            .filter_map(|link| link.anchor_ref.strip_prefix("pdf_ann:")?.parse().ok())
            .collect();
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
                Highlight {
                    has_note: a.has_note(),
                    has_canvas: linked_ids.contains(&a.id),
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

    fn sync_annotations_sidebar(&self, cx: &mut Context<Self>) {
        if let Some(view) = &self.view {
            let count = self.annotation_note_count();
            view.update(cx, |v, cx| v.set_annotation_count(count, cx));
        }
    }

    fn sync_highlights(&self, cx: &mut Context<Self>) {
        let Some(view) = &self.view else {
            return;
        };
        let highlights = self.build_highlights();
        let count = self.annotation_note_count();
        view.update(cx, |v, cx| {
            v.set_highlights(highlights, cx);
            v.set_annotation_count(count, cx);
        });
    }

    fn mount_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let view = cx.new(|cx| PdfView::new(path, pdf_style, pdf_strings(), window, cx));
        let palette: Vec<(SharedString, Hsla)> = HIGHLIGHT_COLORS
            .iter()
            .map(|(id, _label, hex)| (SharedString::from(*id), gpui_kit::rgb(*hex).into()))
            .collect();
        let pending_jump = self.pending_jump_page;
        let pending_synctex = self.pending_synctex.take();
        let highlights = self.build_highlights();
        let bookmarks: Vec<usize> = self.bookmarks.iter().copied().collect();
        let note_count = self.annotation_note_count();
        let weak_pane = cx.entity().downgrade();
        view.update(cx, |v, cx| {
            if self.default_two_page {
                v.set_two_page(true, cx);
            }
            v.set_questions(self.question_marks(), cx);
            v.set_highlight_palette(palette, cx);
            v.set_highlights(highlights, cx);
            v.set_bookmarks(bookmarks, cx);
            v.set_annotations_panel(
                move |_window, cx| {
                    weak_pane
                        .update(cx, |pane, cx| pane.render_annotations_sidebar_body(cx))
                        .unwrap_or_else(|_| Empty.into_any_element())
                },
                note_count,
                cx,
            );
            if let Some(page) = pending_jump {
                v.flash_to_page(page, cx);
            }
            if let Some((page, rects)) = pending_synctex {
                v.flash_synctex_rects(page, rects, cx);
            }
        });
        self.view_subscription = Some(cx.subscribe_in(
            &view,
            window,
            |this, _, event: &PdfEvent, window, cx| this.handle_pdf_event(event, window, cx),
        ));
        self.view = Some(view);
    }

    fn handle_pdf_event(&mut self, event: &PdfEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            PdfEvent::LockChanged => {
                if self.view.as_ref().is_some_and(|v| v.read(cx).is_locked()) {
                    self.password_input.focus_handle(cx).focus(window, cx);
                }
                cx.notify();
            }
            PdfEvent::LoadFailed => {
                cx.notify();
            }
            PdfEvent::CreateAnnotation {
                page,
                quote,
                occurrence,
                rects,
                region,
                color,
                comment_anchor,
            } => {
                self.on_pdf_create_annotation(
                    *page,
                    quote.clone(),
                    *occurrence,
                    rects.clone(),
                    *region,
                    color.to_string(),
                    *comment_anchor,
                    window,
                    cx,
                );
            }
            PdfEvent::HighlightClicked { id, anchor, .. } => {
                let id = *id;
                let anchor = *anchor;
                self.selected_annotation_id = Some(id);
                self.new_note = None;
                // Match Markdown: clicking a note opens the editor directly;
                // clicking a pure highlight opens the lightweight highlight card.
                if self.annotations.iter().any(|item| item.id == id && item.has_note()) {
                    self.open_annotation_card(id, anchor, window, cx);
                } else {
                    self.active_annotation = Some((id, anchor));
                    self.editing_note = false;
                    self.editing_drawer_annotation_id = None;
                    self.annotation_list_focus.focus(window, cx);
                    cx.notify();
                }
                self.sync_highlights(cx);
            }
            PdfEvent::RecognizeSelection { image, page, region, anchor } => {
                let page = *page;
                let image = image.clone();
                let region = *region;
                let task = cx.background_executor().spawn(async move {
                    use folio_inference::ocr::{self, BgraView};
                    // Read only the page bitmap, before selection and annotation overlays.
                    let size = image.size(0);
                    let (w, h) = (size.width.0 as f32, size.height.0 as f32);
                    let x = (region.x * w).floor() as usize;
                    let y = (region.y * h).floor() as usize;
                    let right = ((region.x + region.w) * w).ceil().min(w) as usize;
                    let bottom = ((region.y + region.h) * h).ceil().min(h) as usize;
                    let stride = w as usize * 4;
                    ocr::recognize(BgraView {
                        data: &image.as_bytes(0).unwrap()[y * stride + x * 4..],
                        width: right - x,
                        height: bottom - y,
                        stride,
                    })
                });
                self.translate.dismiss();
                let popover = cx.new(|cx| OcrPopover::new(*anchor, task, self.md_extensions.clone(), cx));
                cx.subscribe(&popover, move |this, _, event: &OcrEvent, cx| {
                    this.ocr = None;
                    if let OcrEvent::AskAi { text, anchor } = event {
                        this.ask_selection(text, page, vec![region], *anchor, cx);
                    }
                    cx.notify();
                }).detach();
                self.ocr = Some(popover);
                cx.notify();
            }
            PdfEvent::EditModeChanged => cx.emit(PdfPaneEvent::EditModeChanged),
            PdfEvent::EditFailed(error) => cx.emit(PdfPaneEvent::SaveFailed(error.clone())),
            PdfEvent::SaveParagraph { paragraph, text } => {
                let paragraph = paragraph.clone();
                let path = self.path.clone();
                let text = text.clone();
                let task = cx.background_executor().spawn(async move {
                    let next = paragraph.rewrite(&text)?;
                    crate::files::replace_pdf(&path, &paragraph.original, &next)
                        .map_err(|e| e.to_string())?;
                    Ok::<_, String>((path, next))
                });
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    let _ = this.update(cx, |pane, cx| match result {
                        Ok((path, bytes)) => {
                            if let Some(view) = &pane.view {
                                view.update(cx, |v, cx| v.replace_bytes(bytes, cx));
                            }
                            cx.emit(PdfPaneEvent::TextSaved(path));
                        }
                        Err(error) => {
                            if let Some(view) = &pane.view {
                                view.update(cx, |v, cx| v.text_save_failed(cx));
                            }
                            cx.emit(PdfPaneEvent::SaveFailed(error));
                        }
                    });
                }).detach();
            }
            PdfEvent::TranslateSelection { text, anchor } => {
                self.ocr = None;
                crate::translate::TranslatePopover::open_and_translate(
                    self,
                    text.clone(),
                    Some(*anchor),
                    cx,
                    |this| &mut this.translate,
                );
            }
            PdfEvent::AskAi { text, page, rects, anchor } => {
                self.ask_selection(text, *page, rects.clone(), *anchor, cx);
            }
            PdfEvent::QuestionClicked { index, anchor } => {
                cx.emit(PdfPaneEvent::AskAi(self.questions[*index].clone(), *anchor));
            }
            PdfEvent::ClearHighlights { page, erase_rects, box_rect } => {
                self.clear_highlights_in_range(*page, erase_rects.clone(), *box_rect, cx);
            }
            PdfEvent::CanvasBadgeClicked { id } => {
                let key = format!("pdf_ann:{id}");
                if let Some(link) = self.canvas_backlinks.iter().find(|link| link.anchor_ref == key) {
                    cx.emit(PdfPaneEvent::OpenCanvasBacklink(link.clone()));
                }
            }
            PdfEvent::SendToCanvas { page, quote, occurrence, rects, region } => {
                let to_annotation_rect = |r: NormRect| AnnotationRect {
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                };
                let mut mark = AnnotationItem {
                    id: 0,
                    file: String::new(),
                    page: *page,
                    quote: quote.clone(),
                    occurrence: *occurrence,
                    color: "yellow".to_owned(),
                    comment: String::new(),
                    is_note: false,
                    pinned: false,
                    region: region.map(to_annotation_rect),
                    rects: rects.iter().copied().map(to_annotation_rect).collect(),
                };
                let mapped = mark.region.map_or_else(|| mark.rects.clone(), |r| vec![r]);
                // PDF marks identify text by its occurrence on the page and boxes by geometry.
                let annotation_id = if let Some(index) =
                    annotations::pdf_mark_index(&self.annotations, &mark)
                {
                    self.annotations[index].id
                } else {
                    let mut id = 0;
                    if !self.save_marks(
                        |items| {
                            if let Some(index) = annotations::pdf_mark_index(items, &mark) {
                                id = items[index].id;
                            } else {
                                id = annotations::new_pdf_mark_id();
                                mark.id = id;
                                items.push(mark);
                            }
                            Ok(())
                        },
                        cx,
                    ) {
                        return;
                    }
                    id
                };
                cx.emit(PdfPaneEvent::SendToCanvas {
                    path: self.path.clone(),
                    annotation_id,
                    page_1based: *page + 1,
                    quote: quote.clone(),
                    rects: mapped,
                });
            }
            PdfEvent::BookmarkToggled { page, bookmarked } => {
                if *bookmarked {
                    self.bookmarks.insert(*page);
                } else {
                    self.bookmarks.remove(page);
                }
                let pages: Vec<usize> = self.bookmarks.iter().copied().collect();
                if let Err(err) = annotations::save_pdf_bookmarks(&self.path, &pages) {
                    eprintln!("PDF bookmarks save failed: {err}");
                }
            }
            PdfEvent::DoubleClicked { page, x_pt, y_pt } => {
                cx.emit(PdfPaneEvent::DoubleClicked {
                    page: *page,
                    x_pt: *x_pt,
                    y_pt: *y_pt,
                });
            }
        }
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
                    item.id = annotations::new_pdf_mark_id();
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
        // Publish the saved marks with the inline selection already dismissed.
        let selected = self.selected_annotation_id.take();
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
                    draft.id = annotations::new_pdf_mark_id();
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
        } else {
            self.selected_annotation_id = selected;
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
        let result = annotations::edit_pdf_marks(&self.path, edit);
        match result {
            Ok(items) => {
                self.annotations = items;
                self.drawer_comments.clear();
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
        let mut updates: Vec<(u64, Vec<Selection>)> = Vec::new();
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
                                id: annotations::new_pdf_mark_id(),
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
        if self.selected_annotation_id.take().is_some() {
            self.sync_highlights(cx);
        }
        cx.notify();
    }

    pub fn set_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.annotations = annotations::load_annotations(&self.path);
            self.drawer_comments.clear();
            self.mount_view(window, cx);
        } else {
            self.active_annotation = None;
            self.new_note = None;
            self.editing_drawer_annotation_id = None;
            self.translate.dismiss();
            self.ocr = None;
            self.view_subscription = None;
            if let Some(view) = self.view.take() {
                view.update(cx, |view, cx| view.release(window, cx));
            }
        }
    }

    pub fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view_subscription = None;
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
        if let Some(view) = &self.view {
            view.update(cx, |view, cx| view.refresh_locale(pdf_strings(), window, cx));
        }
    }

    fn render_active_annotation_popover(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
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
                .rounded_full()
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
            .gap(ui::SPACING.inline)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(ui::SPACING.inline)
                    .children(swatches),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(ui::SPACING.inline_tight)
                    .when(id != 0, |actions| {
                        let drag = self.canvas_excerpt_drag(item);
                        actions
                            .child(
                                ui::control_sized("pdf-mark-canvas", IconName::LayoutGrid, 24., 13.5)
                                    .folio_tooltip("pdf-annotations", "发送到画布（支持直接拖入画布）")
                                    .on_drag(drag, |drag, _, _, cx| {
                                        cx.new(|_| crate::canvas::CanvasExcerptDragView::new(drag))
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
                                ui::control_sized_with_hover(
                                    "pdf-mark-clear", IconName::Trash, 24., 13.5,
                                    move |s| {
                                        s.bg(palette.danger_surface())
                                            .text_color(gpui_kit::rgb(palette.danger))
                                    },
                                )
                                    .folio_tooltip(
                                        "pdf-annotations",
                                        crate::i18n::media::PDF_CLEAR_HIGHLIGHT.get(),
                                    )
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
            .p(ui::SPACING.inset)
            .flex()
            .flex_col()
            .gap(ui::SPACING.inline)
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
                            .px(ui::SPACING.inset)
                            .py(ui::SPACING.inline_tight)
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
                let pop_scroll = window
                    .use_keyed_state(
                        (
                            SharedString::from(format!("pdf-pop-scroll-{id}")),
                            7usize,
                        ),
                        cx,
                        |_, _| ScrollHandle::new(),
                    )
                    .read(cx)
                    .clone();
                card = card.child(
                    div()
                        .relative()
                        .w_full()
                        .child(
                            div()
                                .id(("pdf-pop-md-wrap", id as usize))
                                .w_full()
                                .max_h(px(220.))
                                .overflow_y_scroll()
                                .track_scroll(&pop_scroll)
                                .pr(px(10.))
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
                        )
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .child(crate::ui::scrollbar_vertical_popover(&pop_scroll)),
                        ),
                );
            }
            card = card.child(
                div()
                    .pt(ui::SPACING.stack_tight)
                    .border_t_1()
                    .border_color(palette.divider())
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        ui::button("pdf-note-edit", "")
                            .gap(ui::SPACING.inline_tight)
                            .text_size(px(12.))
                            .min_h(px(26.))
                            .px(ui::SPACING.inset_compact)
                            .py(ui::SPACING.inline_tight)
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

    fn render_annotations_sidebar_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let palette = crate::theme::palette();
        let style = self.drawer_style.get_or_insert_with(|| annotations::ui::annotation_markdown_style(cx)).clone();
        let scroll = self.annotation_list_scroll.clone();
        let rendered = (scroll.offset(), scroll.bounds().size);
        let top = f32::from(-rendered.0.y);
        let bottom = top + f32::from(rendered.1.height).max(500.);
        let mut cursor = 0.;
        let heights = self.drawer_heights.clone();
        let pane = cx.weak_entity();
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

        let mut groups = Vec::new();
        let mut gap = 0.;
        for (page, items) in by_page {
            let group_count = items.len();
            let group_height = 34. + items.iter().map(|(_, item)| {
                heights.borrow().get(&item.id).copied().unwrap_or(96.) + 4.
            }).sum::<f32>();
            if cursor + group_height < top - 500. || cursor > bottom + 500. {
                gap += group_height;
                cursor += group_height;
                continue;
            }
            if gap > 0. {
                groups.push(div().flex_shrink_0().h(px(gap - 4.)).into_any_element());
                gap = 0.;
            }
            cursor += 34.;
            let mut rows = Vec::new();
            let mut skipped = 0.;
            for (idx, item) in items {
                let id = item.id;
                let height = heights.borrow().get(&id).copied().unwrap_or(96.);
                cursor += height + 4.;
                if cursor < top - 500. || cursor - height > bottom + 500. {
                    skipped += height + 4.;
                    continue;
                }
                if skipped > 0. {
                    rows.push(div().flex_shrink_0().h(px(skipped - 4.)).into_any_element());
                    skipped = 0.;
                }
                let normalized = self.drawer_comments.entry(id)
                    .or_insert_with(|| markdown_editor::normalize_math(&item.comment).into()).clone();
                let measured = heights.clone();
                let owner = pane.clone();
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
                                .rounded_full()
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

                let row_group: SharedString = format!("pdf-ann-row-{id}").into();
                rows.push(annotations::ui::drawer_row(("pdf-ann-item", idx), is_selected, is_editing, palette)
                    .relative().flex_shrink_0()
                    .child(canvas(move |bounds, window, _| {
                        let h = f32::from(bounds.size.height);
                        if measured.borrow_mut().insert(id, h) != Some(h) {
                            let owner = owner.clone();
                            window.on_next_frame(move |_, cx| {
                                let _ = owner.update(cx, |pane, cx| pane.sync_annotations_sidebar(cx));
                            });
                        }
                    }, |_, _, _, _| {}).absolute().inset_0())
                    .group(row_group.clone())
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        this.drag_row = Some(id);
                        this.sync_annotations_sidebar(cx);
                    }))
                    .when(!is_editing && self.drag_row == Some(id), |row| {
                        row.on_drag(self.canvas_excerpt_drag(item), |drag, _, _, cx| {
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
                            this.sync_annotations_sidebar(cx);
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
                            .gap(ui::SPACING.inline_tight)
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(ui::SPACING.inline_tight)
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
                                            .gap(ui::SPACING.inline_tight)
                                            .flex_shrink_0()
                                            .opacity(0.0)
                                            .group_hover(row_group, |s| s.opacity(1.0))
                                            .child(
                                                ui::control_sized(
                                                    ("pdf-ann-edit", idx),
                                                    IconName::PencilLine,
                                                    22.,
                                                    12.,
                                                )
                                                .folio_tooltip(
                                                    "pdf-annotations",
                                                    crate::i18n::common::EDIT.get(),
                                                )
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
                                                        this.sync_annotations_sidebar(cx);
                                                        cx.notify();
                                                    }
                                                })),
                                            )
                                            .child(
                                                ui::control_sized_with_hover(
                                                    ("pdf-ann-del", idx),
                                                    IconName::Trash,
                                                    22.,
                                                    12.,
                                                    move |s| {
                                                        s.bg(palette.danger_surface())
                                                            .text_color(gpui_kit::rgb(palette.danger))
                                                    },
                                                )
                                                .folio_tooltip(
                                                    "pdf-annotations",
                                                    crate::i18n::media::PDF_DELETE_NOTE.get(),
                                                )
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
                                        .gap(ui::SPACING.stack_tight)
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_key_down(cx.listener(
                                            |this, ev: &KeyDownEvent, window, cx| {
                                                if ev.keystroke.key == "escape" {
                                                    this.editing_drawer_annotation_id = None;
                                                    this.annotation_list_focus.focus(window, cx);
                                                    this.sync_annotations_sidebar(cx);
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
                                                .pt(ui::SPACING.stack_tight)
                                                .border_t_1()
                                                .border_color(palette.subtle_divider())
                                                .flex()
                                                .flex_wrap()
                                                .items_center()
                                                .justify_between()
                                                .gap(ui::SPACING.inline_tight)
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(ui::SPACING.inline_tight)
                                                        .children(drawer_swatches),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(ui::SPACING.inline_tight)
                                                        .child(
                                                            ui::button(
                                                                "cancel-pdf-drawer-ann",
                                                                crate::i18n::common::CANCEL.get(),
                                                            )
                                                            .text_size(px(12.))
                                                            .min_h(px(24.))
                                                            .px(ui::SPACING.inset_compact)
                                                            .py(ui::SPACING.inline_tight)
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.editing_drawer_annotation_id =
                                                                        None;
                                                                    this.annotation_list_focus
                                                                        .focus(window, cx);
                                                                    this.sync_annotations_sidebar(cx);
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
                                                            .px(ui::SPACING.inset_compact)
                                                            .py(ui::SPACING.inline_tight)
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
                                col.child(annotations::ui::render_prepared_comment(
                                    ("pdf-drawer-md", id as usize),
                                    normalized,
                                    self.md_extensions.clone(),
                                    style.clone(),
                                    false,
                                ))
                            }),
                    )
                    .into_any_element());
            }
            if skipped > 0. {
                rows.push(div().flex_shrink_0().h(px(skipped - 4.)).into_any_element());
            }

            groups.push(div().flex_shrink_0()
                .w_full()
                .flex()
                .flex_col()
                .gap(ui::SPACING.inline_tight)
                .child(
                    div()
                        .w_full()
                        .px(ui::SPACING.inset)
                        .pt(ui::SPACING.stack_tight)
                        .pb(ui::SPACING.inline_tight)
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
                .children(rows).into_any_element());
        }
        if gap > 0. {
            groups.push(div().flex_shrink_0().h(px(gap - 4.)).into_any_element());
        }

        div()
            .id("pdf-annotations-drawer")
            .relative()
            .flex_1()
            .w_full()
            .min_w_0()
            .min_h_0()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .id("pdf-ann-drawer-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.annotation_list_scroll)
                    .child(canvas(move |_, window, _| {
                        if rendered != (scroll.offset(), scroll.bounds().size) {
                            let pane = pane.clone();
                            window.on_next_frame(move |_, cx| {
                                let _ = pane.update(cx, |pane, cx| pane.sync_annotations_sidebar(cx));
                            });
                        }
                    }, |_, _, _, _| {}).absolute().w_0().h_0())
                    .px(ui::SPACING.inset_compact)
                    .py(ui::SPACING.inset_compact)
                    .flex()
                    .flex_col()
                    .gap(ui::SPACING.inline_tight)
                    .when(pdf_annotations.is_empty(), |list| {
                        list.child(
                            div()
                                .w_full()
                                .py(ui::SPACING.section)
                                .px(ui::SPACING.inset)
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(ui::SPACING.inline)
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
            )
            .into_any_element()
    }

    fn render_locked_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = self.view.as_ref()?;
        let locked = view.read(cx).is_locked();
        if !locked {
            return None;
        }
        let unlock_failed = view.read(cx).unlock_failed();
        let palette = crate::theme::palette();
        let file_name = self
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("PDF")
            .to_owned();
        let view_for_click = view.clone();
        let input_for_click = self.password_input.clone();

        Some(
            div()
                .id("pdf-locked-overlay")
                .absolute()
                .inset_0()
                .bg(palette.island_canvas())
                .flex()
                .items_center()
                .justify_center()
                .occlude()
                .child(
                    div()
                        .w(px(360.))
                        .p(ui::SPACING.inset_surface)
                        .rounded(ui::RADIUS.card)
                        .bg(palette.elevated_surface())
                        .border_1()
                        .border_color(palette.card_border())
                        .shadow(palette.card_shadow())
                        .flex()
                        .flex_col()
                        .gap(ui::SPACING.stack)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(ui::SPACING.inline)
                                .child(
                                    ui::icon(IconName::Shield)
                                        .size(px(16.))
                                        .text_color(gpui_kit::rgb(palette.accent)),
                                )
                                .child(
                                    div()
                                        .font_semibold()
                                        .text_size(px(13.5))
                                        .text_color(gpui_kit::rgb(palette.text))
                                        .child(crate::i18n::media::PDF_LOCKED_TITLE.get()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(gpui_kit::rgb(palette.muted))
                                .truncate()
                                .child(file_name),
                        )
                        .child(ui::TextField::new(&self.password_input).mask_toggle())
                        .when(unlock_failed, |card| {
                            card.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(gpui_kit::rgb(palette.danger))
                                    .child(crate::i18n::media::PDF_UNLOCK_WRONG_PW.get()),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .child(
                                    ui::button_primary(
                                        "pdf-unlock-submit",
                                        crate::i18n::media::PDF_UNLOCK_BTN.get(),
                                    )
                                    .on_click(move |_, _, cx| {
                                        let pw = input_for_click.read(cx).value().to_string();
                                        view_for_click.update(cx, |v, cx| v.unlock(pw, cx));
                                    }),
                                ),
                        ),
                )
                .into_any_element(),
        )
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
                    .when_some(self.render_locked_overlay(cx), |area, overlay| area.child(overlay))
                    .children(self.render_active_annotation_popover(window, cx))
                    .children(self.ocr.clone())
                    .children(self.translate.render(
                        "pdf-translate",
                        None,
                        None,
                        None,
                        window,
                        cx,
                        |this| &mut this.translate,
                    )),
            );
        let content = div()
            .id("pdf-annotations-layout")
            .relative()
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .child(div().flex_1().min_w_0().h_full().child(viewer));
        div().size_full().track_focus(&self.annotation_list_focus)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                // Let presses inside result cards bubble to GPUI's text selection layer.
                if this.translate.is_hovered()
                    || this.ocr.as_ref().is_some_and(|ocr| ocr.read(cx).is_hovered())
                {
                    return;
                }
                if this.active_annotation.is_some() {
                    this.close_inline_mark(cx);
                }
                this.dismiss_selection_result(cx);
            }))
            .on_scroll(cx.listener(|this, _, _, cx| {
                if this.active_annotation.is_some() && !this.editing_note {
                    this.close_inline_mark(cx);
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
                    if this.dismiss_selection_result(cx) {
                        cx.stop_propagation();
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
