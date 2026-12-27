//! Right-panel Knowledge Base state, shared visual helpers, and submodule routing.

mod jobs;
mod pdf_manager;
mod search_view;

pub(in crate::workspace) use jobs::RagSyncState;

use crate::{
    i18n::right_panel as rp,
    rag::{
        SearchHit,
        pipeline::KbSearchSnapshots,
    },
    ui::{RADIUS, SPACING, SharedSelectionIndicator},
    workspace::Workspace,
};
use folio_rag::store::{PdfLibraryItem, StoreStats};
use gpui_kit::{
    base::StyledExt,
    component::input::{InputEvent, InputState},
    prelude::FluentBuilder,
    *,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum KbFilter {
    #[default]
    All,
    Notes,
    Pdf,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PdfManagerFilter {
    #[default]
    All,
    NeedsOcr,
    Complete,
    Accurate,
    Ignored,
}

#[derive(Clone, Copy)]
struct KbType {
    title: f32,
    body: f32,
    meta: f32,
    micro: f32,
}

impl KbType {
    fn from_ui_font(base: u8) -> Self {
        let s = f32::from(base);
        Self {
            title: s,
            body: s,
            meta: (s - 1.5).max(11.0),
            micro: (s - 2.5).max(10.0),
        }
    }

    /// Fixed scale for search result cards so dense multi-column 288px cards stay balanced
    /// regardless of the global interface font size.
    const fn card() -> Self {
        Self {
            title: 13.0,
            body: 12.5,
            meta: 11.5,
            micro: 10.5,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PdfOcrPhase {
    Queued,
    Running {
        extracted_pages: usize,
        total_pages: Option<usize>,
    },
}

pub(super) struct KbPanelState {
    search: Entity<InputState>,
    last_query: String,
    searching: bool,
    snapshot: KbSearchSnapshots,
    filter: KbFilter,
    filter_selection: SharedSelectionIndicator<KbFilter>,
    expanded_files: HashSet<String>,
    search_error: Option<String>,
    sync_error: Option<String>,
    stats: Option<StoreStats>,
    accurate_configured: bool,
    pdf_manager_open: bool,
    pdf_filter: PdfManagerFilter,
    pdf_filter_selection: SharedSelectionIndicator<PdfManagerFilter>,
    pdf_items: Vec<PdfLibraryItem>,
    ignored_pdf_hashes: HashSet<String>,
    selected_pdfs: BTreeSet<String>,
    ocr_progress: HashMap<String, PdfOcrPhase>,
    ocr_error: Option<String>,
    pdf_covers: HashMap<String, Option<Arc<RenderImage>>>,
    cover_loading: HashSet<String>,
    pending_search_clear: bool,
    in_flight_search_id: u64,
    results_fade: crate::ui::MotionPresence,
}

impl KbPanelState {
    pub(super) fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.search.update(cx, |input, cx| input.focus(window, cx));
    }

    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(rp::KB_SEARCH_PLACEHOLDER.get())
        });
        cx.subscribe_in(
            &search,
            window,
            |app, input, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { .. } => {
                    app.submit_kb_search(cx);
                }
                InputEvent::Change => {
                    if input.read(cx).value().trim().is_empty()
                        && (!app.right_panel.kb.last_query.is_empty()
                            || app.right_panel.kb.has_any_results()
                            || app.right_panel.kb.search_error.is_some())
                    {
                        app.right_panel.kb.clear_search_results();
                        cx.notify();
                    }
                }
                _ => {}
            },
        )
        .detach();
        Self {
            search,
            last_query: String::new(),
            searching: false,
            snapshot: KbSearchSnapshots::default(),
            filter: KbFilter::All,
            filter_selection: SharedSelectionIndicator::default(),
            expanded_files: HashSet::new(),
            search_error: None,
            sync_error: None,
            stats: None,
            accurate_configured: false,
            pdf_manager_open: false,
            pdf_filter: PdfManagerFilter::All,
            pdf_filter_selection: SharedSelectionIndicator::default(),
            pdf_items: Vec::new(),
            ignored_pdf_hashes: HashSet::new(),
            selected_pdfs: BTreeSet::new(),
            ocr_progress: HashMap::new(),
            ocr_error: None,
            pdf_covers: HashMap::new(),
            cover_loading: HashSet::new(),
            pending_search_clear: false,
            in_flight_search_id: 0,
            results_fade: crate::ui::MotionPresence::default(),
        }
    }

    fn active_results(&self) -> &[SearchHit] {
        match self.filter {
            KbFilter::All => &self.snapshot.all,
            KbFilter::Notes => &self.snapshot.notes,
            KbFilter::Pdf => &self.snapshot.pdf,
        }
    }

    fn has_any_results(&self) -> bool {
        !self.snapshot.all.is_empty()
            || !self.snapshot.notes.is_empty()
            || !self.snapshot.pdf.is_empty()
    }

    fn next_search_id(&mut self) -> u64 {
        self.in_flight_search_id = self.in_flight_search_id.wrapping_add(1);
        self.in_flight_search_id
    }

    fn is_current_search(&self, id: u64) -> bool {
        self.in_flight_search_id == id
    }

    fn clear_search_results(&mut self) {
        self.in_flight_search_id = self.in_flight_search_id.wrapping_add(1);
        self.last_query.clear();
        self.searching = false;
        self.search_error = None;
    }

    fn reset_for_project(&mut self) {
        self.pending_search_clear = true;
        self.clear_search_results();
        self.results_fade.snap(false);
        self.snapshot = KbSearchSnapshots::default();
        self.expanded_files.clear();
        self.filter = KbFilter::All;
        self.sync_error = None;
        self.stats = None;
        self.pdf_manager_open = false;
        self.pdf_filter = PdfManagerFilter::All;
        self.pdf_items.clear();
        self.selected_pdfs.clear();
        self.ocr_progress.clear();
        self.ocr_error = None;
        self.pdf_covers.clear();
        self.cover_loading.clear();
    }

    pub(super) fn flush_pending_clear(&mut self, window: &mut Window, cx: &mut App) {
        if self.pending_search_clear {
            self.pending_search_clear = false;
            self.search.update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    fn apply_snapshot(
        &mut self,
        stats: StoreStats,
        pdf_items: Vec<PdfLibraryItem>,
    ) {
        let live_pdfs: HashSet<&str> = pdf_items.iter().map(|i| i.rel_path.as_str()).collect();
        let live_hashes: HashSet<&str> = pdf_items.iter().map(|i| i.content_hash.as_str()).collect();
        self.selected_pdfs.retain(|p| live_pdfs.contains(p.as_str()));
        self.pdf_covers.retain(|h, _| live_hashes.contains(h.as_str()));
        self.pdf_items = pdf_items;
        self.stats = Some(stats);
    }

    fn remap_rel_path(
        path: &str,
        moves: &[(String, String)],
        is_folder: bool,
    ) -> Option<String> {
        let (base, suffix) = match path.strip_suffix("#annotations") {
            Some(base) => (base, "#annotations"),
            None => (path, ""),
        };
        let mut relocated = crate::files::remap_project_path(base, moves, is_folder)?;
        relocated.push_str(suffix);
        Some(relocated)
    }

    fn relocate_paths(
        &mut self,
        moves: &[(String, String)],
        is_folder: bool,
    ) {
        if moves.is_empty() {
            return;
        }
        let remap = |p: &str| Self::remap_rel_path(p, moves, is_folder);
        for item in &mut self.pdf_items {
            if let Some(next) = remap(&item.rel_path) {
                item.rel_path = next;
                if item
                    .last_error
                    .as_deref()
                    .is_some_and(|e| e.starts_with("读取 PDF 失败 ("))
                {
                    item.last_error = None;
                }
            }
        }
        self.pdf_items.sort_by(|a, b| {
            let a_needs = a.status == "needs_ocr";
            let b_needs = b.status == "needs_ocr";
            b_needs.cmp(&a_needs).then_with(|| a.rel_path.cmp(&b.rel_path))
        });
        for list in [
            &mut self.snapshot.all,
            &mut self.snapshot.notes,
            &mut self.snapshot.pdf,
        ] {
            for hit in list {
                if let Some(next) = remap(&hit.path) {
                    hit.path = next;
                }
            }
        }
        if let Some(stats) = &mut self.stats {
            for path in &mut stats.needs_ocr_files {
                if let Some(next) = remap(path) {
                    *path = next;
                }
            }
        }
        self.selected_pdfs = self
            .selected_pdfs
            .iter()
            .map(|p| remap(p).unwrap_or_else(|| p.clone()))
            .collect();
        self.expanded_files = self
            .expanded_files
            .iter()
            .map(|p| remap(p).unwrap_or_else(|| p.clone()))
            .collect();
        self.ocr_progress = self
            .ocr_progress
            .iter()
            .map(|(p, v)| (remap(p).unwrap_or_else(|| p.clone()), v.clone()))
            .collect();
        self.sync_error = None;
        self.ocr_error = None;
    }

    fn prune_missing_paths(&mut self, live_files: &HashSet<String>) {
        self.pdf_items.retain(|item| live_files.contains(&item.rel_path));
        self.selected_pdfs.retain(|p| live_files.contains(p));
        self.ocr_progress.retain(|p, _| live_files.contains(p));
        for list in [
            &mut self.snapshot.all,
            &mut self.snapshot.notes,
            &mut self.snapshot.pdf,
        ] {
            list.retain(|hit| {
                let base = hit.path.strip_suffix("#annotations").unwrap_or(&hit.path);
                live_files.contains(base)
            });
        }
        if let Some(stats) = &mut self.stats {
            stats.needs_ocr_files.retain(|p| live_files.contains(p));
        }
        let live_hashes: HashSet<&str> =
            self.pdf_items.iter().map(|i| i.content_hash.as_str()).collect();
        self.pdf_covers.retain(|h, _| live_hashes.contains(h.as_str()));
    }

    fn is_pdf_ignored(&self, item: &PdfLibraryItem) -> bool {
        self.ignored_pdf_hashes.contains(&item.content_hash)
    }

    fn needs_ocr_reminder(&self, item: &PdfLibraryItem) -> bool {
        !self.is_pdf_ignored(item) && (!item.is_complete || item.last_error.is_some())
    }

    fn red_dot_count(&self) -> usize {
        self.pdf_items
            .iter()
            .filter(|item| self.needs_ocr_reminder(item))
            .count()
    }

    fn has_ocr_red_dot(&self) -> bool {
        self.red_dot_count() > 0
    }

    pub(super) fn refresh_locale(&self, window: &mut Window, cx: &mut App) {
        self.search.update(cx, |input, cx| {
            input.set_placeholder(rp::KB_SEARCH_PLACEHOLDER.get(), window, cx);
        });
    }
}

fn fg_alpha(hex: u32, alpha: f32) -> Rgba {
    let mut color = gpui_kit::rgb(hex);
    color.a = alpha;
    color
}

fn filter_chip(
    id: &'static str, active: bool, paint_active_bg: bool, palette: crate::theme::Palette,
    hover_bg: Rgba, text_size: f32,
) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .h(px(22.))
        .px(SPACING.inset_compact)
        .rounded(RADIUS.chip)
        .flex()
        .items_center()
        .gap(SPACING.inline_tight)
        .text_size(px(text_size))
        .cursor_pointer()
        .when(active, |el| {
            el.when(paint_active_bg, |el| el.bg(fg_alpha(palette.accent, 0.13)))
                .text_color(gpui_kit::rgb(palette.accent))
                .font_medium()
        })
        .when(!active, |el| {
            el.text_color(gpui_kit::rgb(palette.muted))
                .hover(move |s| s.bg(hover_bg).text_color(gpui_kit::rgb(palette.text)))
        })
}

fn mix_color(base: u32, tint: u32, weight: f32) -> Rgba {
    let w = weight.clamp(0.0, 1.0);
    let mix = |shift: u32| -> f32 {
        let a = ((base >> shift) & 0xff) as f32;
        let b = ((tint >> shift) & 0xff) as f32;
        (a * (1.0 - w) + b * w) / 255.0
    };
    Rgba {
        r: mix(16),
        g: mix(8),
        b: mix(0),
        a: 1.0,
    }
}

fn kb_desk_bg(palette: crate::theme::Palette) -> Rgba {
    if palette.is_dark() {
        gpui_kit::rgb(palette.background)
    } else {
        mix_color(palette.background, palette.border, 0.62)
    }
}

fn kb_paper_shadow(is_dark: bool) -> Vec<BoxShadow> {
    vec![
        // Light contact shadow
        BoxShadow::new(
            px(0.),
            px(1.),
            hsla(0., 0., 0., if is_dark { 0.30 } else { 0.055 }),
        )
        .blur_radius(px(1.5)),
        // Very faint ambient shadow
        BoxShadow::new(
            px(0.),
            px(2.),
            hsla(0., 0., 0., if is_dark { 0.16 } else { 0.028 }),
        )
        .blur_radius(px(4.)),
    ]
}

fn render_grid_rows(cards: Vec<AnyElement>, cols: usize, gap: Pixels) -> AnyElement {
    if cols <= 1 {
        return div()
            .w_full()
            .flex()
            .flex_col()
            .gap(gap)
            .children(cards)
            .into_any_element();
    }
    let mut row_els = Vec::new();
    let mut iter = cards.into_iter().peekable();
    while iter.peek().is_some() {
        let mut row = div().w_full().flex().items_start().gap(gap);
        for _ in 0..cols {
            let cell = iter
                .next()
                .unwrap_or_else(|| div().flex_1().min_w_0().into_any_element());
            row = row.child(cell);
        }
        row_els.push(row.into_any_element());
    }
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(gap)
        .children(row_els)
        .into_any_element()
}

fn render_pdf_cover_thumb(
    cover: Option<&Arc<RenderImage>>,
    w: f32,
    h: f32,
    framed: bool,
    palette: crate::theme::Palette,
) -> AnyElement {
    let paper_border = fg_alpha(palette.text, if palette.is_dark() { 0.18 } else { 0.14 });
    let frame = div()
        .w(px(w))
        .h(px(h))
        .bg(gpui_kit::rgb(0xffffff))
        .overflow_hidden()
        .flex_shrink_0()
        .when(framed, |el| {
            el.rounded(RADIUS.chip)
                .border_1()
                .border_color(paper_border)
                .shadow(vec![
                    BoxShadow::new(
                        px(0.),
                        px(1.5),
                        hsla(0., 0., 0., if palette.is_dark() { 0.42 } else { 0.11 }),
                    )
                    .blur_radius(px(4.)),
                ])
        });

    if let Some(image) = cover {
        frame
            .child(img(image.clone()).size_full().object_fit(ObjectFit::Cover))
            .into_any_element()
    } else {
        let line_color = fg_alpha(0x64748b, 0.22);
        frame
            .bg(if palette.is_dark() {
                gpui_kit::rgb(0x282825)
            } else {
                gpui_kit::rgb(0xfaf9f7)
            })
            .p(px((w * 0.16).clamp(4., 10.)))
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px((h * 0.06).clamp(2.5, 5.)))
                    .child(
                        div()
                            .h(px(2.5))
                            .w(relative(0.68))
                            .rounded_full()
                            .bg(fg_alpha(palette.accent, 0.42)),
                    )
                    .child(div().h(px(2.)).w_full().rounded_full().bg(line_color))
                    .child(div().h(px(2.)).w(relative(0.84)).rounded_full().bg(line_color))
                    .child(div().h(px(2.)).w(relative(0.55)).rounded_full().bg(line_color)),
            )
            .child(
                div()
                    .text_size(px((w * 0.15).clamp(7.5, 10.)))
                    .font_medium()
                    .text_color(fg_alpha(palette.muted, 0.65))
                    .child("PDF"),
            )
            .into_any_element()
    }
}

impl Workspace {
    pub(super) fn kb_panel_width(&self, window: &Window) -> f32 {
        if self.right_panel.is_maximized() {
            let sidebar = if self.settings.sidebar_open {
                self.settings.sidebar_width.clamp(170., 520.)
            } else {
                0.0
            };
            let gutter = if self.zen_mode {
                0.0
            } else {
                f32::from(SPACING.inline_tight) * 2.0
            };
            (f32::from(window.viewport_size().width) - gutter - sidebar).max(360.0)
        } else {
            self.settings.terminal.panel_width
        }
    }
}
