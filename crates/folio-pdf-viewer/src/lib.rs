//! **PDF viewing for GPUI** — page-virtualized viewer built on pure-Rust hayro.

mod raster;
mod render;
mod search_selection;
mod sidebar;
mod text_edit;

pub use raster::render_page;
#[cfg(test)]
use raster::is_pdf;
use folio_pdf::{Document, LoadError, Prepared, prepare};
use search_selection::{
    DragSelection, TextSelection, norm_rect_between, paint_silhouette_contours,
};

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use gpui_kit::gpui;
use gpui::{
    Animation, AnimationExt as _, AppContext, Bounds, BoxShadow, Context, Entity,
    EventEmitter, FocusHandle, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, ParentElement, Render, RenderImage, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, hsla, img, point,
    prelude::FluentBuilder, px, size,
};
use gpui_kit::{assets::IconName, component::Icon};
use folio_ui::SharedSelectionIndicator;
use gpui_kit::component::input::{InputEvent, InputState};

use gpui::{ClickEvent, MouseMoveEvent, PathBuilder, canvas, deferred};

use folio_pdf::{LinkTarget, OutlineItem, PdfLink, SilhouetteContour, build_highlight_silhouette};
use folio_pdf::{NormPoint, NormRect, PageText, Selection, extract_page_text};

// ─────────────────────────────── Viewport virtualization ───────────────────────────────

/// Base on-screen page width (points) at zoom 1.0; pages keep their aspect ratio.
pub const PAGE_WIDTH: f32 = 820.0;
/// Vertical gap between page slots (matches the column `gap`).
const PAGE_GAP: f32 = 10.0;
/// Top/bottom padding of the page column (matches the column `py`).
const PAGE_PAD_Y: f32 = 16.0;
/// Width of the custom vertical scrollbar gutter (px). The thumb floats over the
/// right edge of the viewport (overlay-style), so it doesn't shift the page column.
const SCROLLBAR_W: f32 = 12.0;
const THUMB_WIDTH: f32 = 200.0;
const THUMB_ROW_HEIGHT: f32 = 204.0;
static LAST_OUTLINE_MODE: AtomicU8 = AtomicU8::new(0);
/// Minimum thumb height (px) so the scrollbar stays grabbable in very long PDFs.
const MIN_THUMB_H: f32 = 32.0;
/// Extra pages to keep rasterized above and below the visible range, so scrolling
/// finds them already rendered without holding excessive CPU/GPU page bitmaps.
const MARGIN: usize = 1;

struct PageSlide {
    started: std::time::Instant,
    from: f32,
}

impl PageSlide {
    fn position(&self, target: usize, now: std::time::Instant) -> f32 {
        let t = (now.duration_since(self.started).as_secs_f32() / 0.160).min(1.);
        let remaining = (1. + (std::f32::consts::PI * t).cos()) * 0.5;
        target as f32 + (self.from - target as f32) * remaining
    }
}

/// Geometry for painting + dragging the custom scrollbar, derived each frame from
/// the content height, the viewport height, and the current scroll offset. `None`
/// when there's nothing to scroll (everything fits, or the viewport isn't laid out
/// yet). All values are px in the scroll area's coordinate frame.
struct ScrollbarMetrics {
    /// Top of the scroll area (track) in window coordinates.
    track_top: f32,
    /// Track height (= viewport height).
    track_h: f32,
    /// Thumb height.
    thumb_h: f32,
    /// Thumb top, relative to the track top.
    thumb_top: f32,
    /// Maximum scrollable distance (content_h − viewport_h).
    max_scroll: f32,
    /// Maximum thumb travel within the track (track_h − thumb_h).
    thumb_max_travel: f32,
}

/// Drag payload for the scrollbar thumb. gpui's `on_drag`/`on_drag_move` is the only
/// move tracking that keeps firing once the cursor leaves the element — or the window —
/// mid-drag (a plain `on_mouse_move` is bounds-gated, which froze the scroll the moment
/// the pointer left the viewer). A scrollbar has no drag "ghost", so the payload renders
/// nothing; the grab offset lives on `PdfView::scrollbar_drag`.
#[derive(Clone)]
struct ScrollbarDrag;

impl Render for ScrollbarDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

#[derive(Clone)]
struct ThumbnailScrollbarDrag;

impl Render for ThumbnailScrollbarDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

#[derive(Clone)]
struct TocScrollbarDrag;

impl Render for TocScrollbarDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

#[derive(Clone)]
struct TocResizeDrag;

impl Render for TocResizeDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// A page's on-screen height for a given column width, preserving aspect ratio.
fn display_height((w, h): (f32, f32), page_width: f32) -> f32 {
    if w > 0.0 {
        page_width * (h / w)
    } else {
        page_width
    }
}

/// Pixel positions at the current zoom, including one sentinel after the last gap.
#[derive(Default)]
pub struct PageTops(Vec<f32>);

impl PageTops {
    pub fn new(dims: &[(f32, f32)], width: f32) -> Self {
        let mut tops = Vec::with_capacity(dims.len() + 1);
        let mut y = PAGE_PAD_Y as f64;
        tops.push(PAGE_PAD_Y);
        for &dim in dims {
            y += f64::from(display_height(dim, width)) + f64::from(PAGE_GAP);
            tops.push(y as f32);
        }
        Self(tops)
    }

    fn current(&self, y: f32) -> usize {
        self.0.partition_point(|&top| top <= y + PAGE_GAP)
            .saturating_sub(1).min(self.0.len().saturating_sub(2))
    }

    pub fn window(&self, y: f32, height: f32) -> (usize, usize) {
        let bottom = y.max(0.) + if height > 1. { height } else { 900. };
        let last = self.0.partition_point(|&top| top < bottom).saturating_sub(1);
        (self.current(y).saturating_sub(MARGIN), (last + MARGIN).min(self.0.len().saturating_sub(2)))
    }
}

pub fn keep_window(dims: &[(f32, f32)], width: f32, y: f32, height: f32) -> (usize, usize) {
    PageTops::new(dims, width).window(y, height)
}

/// The rasterization scale for one page: enough pixels to fill its on-screen size at
/// the display's pixel ratio × the host's quality multiplier, clamped so high
/// zoom/DPI can't mint runaway bitmaps. Pure. `page_width` is the on-screen column
/// width (base × zoom); `page_pt_width` is the page's width in PDF points.
fn render_scale(page_width: f32, scale_factor: f32, quality: f32, page_pt_width: f32) -> f32 {
    if page_pt_width > 0.0 {
        (page_width * scale_factor * quality / page_pt_width).clamp(0.5, MAX_RENDER_SCALE)
    } else {
        1.5
    }
}

// ─────────────────────────────── Component: PdfView ───────────────────────────────

/// Automatic zoom-to-fit mode — see [`PdfView::fit_page`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FitMode {
    /// The whole current page fits inside the viewport.
    Page,
}

/// Active sub-view inside the unified left-hand PDF outline panel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OutlineMode {
    /// Scrollable page thumbnail strip ("全部页面").
    Thumbnails,
    /// Bookmarked pages strip ("书签").
    Bookmarks,
    /// Collapsible hierarchical PDF outline tree ("文档大纲").
    Directory,
    /// Host-provided annotations list ("批注").
    Annotations,
}

impl OutlineMode {
    fn from_stored(raw: u8) -> Self {
        match raw {
            1 => Self::Bookmarks,
            2 => Self::Directory,
            3 => Self::Annotations,
            _ => Self::Thumbnails,
        }
    }

    fn to_stored(self) -> u8 {
        match self {
            Self::Thumbnails => 0,
            Self::Bookmarks => 1,
            Self::Directory => 2,
            Self::Annotations => 3,
        }
    }
}

#[derive(Clone, Debug)]
struct PdfOutlineNode {
    index: usize,
    level: usize,
    title: SharedString,
    page: Option<usize>,
    children: Vec<PdfOutlineNode>,
}

impl PdfOutlineNode {
    fn measure(&self, collapsed: &BTreeSet<usize>, sizes: &mut [usize]) -> usize {
        let children: usize = self.children.iter().map(|child| child.measure(collapsed, sizes)).sum();
        sizes[self.index] = if collapsed.contains(&self.index) { 1 } else { children + 1 };
        sizes[self.index]
    }

    fn contains_index(&self, target: usize) -> bool {
        self.index == target || self.children.iter().any(|c| c.contains_index(target))
    }
}

/// Build a nested outline tree from flat PDF bookmarks using a level stack
/// (same structure as Folio's Markdown outline tree).
fn build_outline_tree(items: &[OutlineItem]) -> Vec<PdfOutlineNode> {
    let mut roots: Vec<PdfOutlineNode> = Vec::new();
    let mut stack: Vec<PdfOutlineNode> = Vec::new();

    for (index, item) in items.iter().enumerate() {
        let node = PdfOutlineNode {
            index,
            level: item.level,
            title: item.title.clone().into(),
            page: item.page,
            children: Vec::new(),
        };
        while let Some(top) = stack.last() {
            if top.level < node.level {
                break;
            }
            let finished = stack.pop().expect("checked non-empty");
            if let Some(parent) = stack.last_mut() {
                parent.children.push(finished);
            } else {
                roots.push(finished);
            }
        }
        stack.push(node);
    }

    while let Some(finished) = stack.pop() {
        if let Some(parent) = stack.last_mut() {
            parent.children.push(finished);
        } else {
            roots.push(finished);
        }
    }

    roots
}

/// Smallest / largest zoom the viewer allows.
const MIN_ZOOM: f32 = 0.5;
const MAX_ZOOM: f32 = 3.0;
/// Multiplicative step for one zoom-in / zoom-out.
const ZOOM_STEP: f32 = 1.25;
/// Cap on the rasterization scale, so high zoom on a Retina display can't mint
/// enormous page bitmaps. Above this, pages soften slightly instead of ballooning.
const MAX_RENDER_SCALE: f32 = 4.0;

/// A page's render state. The bitmap is kept while a re-render (zoom / quality
/// change) is in flight, so the page never blanks — gpui rescales the old bitmap
/// until the crisp one lands.
#[derive(Default, Clone)]
struct Slot {
    /// Last rasterized bitmap (may be a stale scale during a re-render); shown scaled
    /// meanwhile. `None` when never rendered or evicted.
    image: Option<Arc<RenderImage>>,
    /// Generation `image` was rendered at; if it differs from the view's generation,
    /// the bitmap is stale and the page is re-rendered (while still shown).
    image_gen: u64,
    /// A failed rasterization stays idle until the document or scale changes.
    failed_gen: Option<u64>,
}

/// Colors for [`PdfView`] chrome, resolved from the host theme at render time.
#[derive(Clone, Copy)]
pub struct PdfStyle {
    pub bg: Hsla,
    pub canvas_bg: Hsla,
    pub border: Hsla,
    pub divider: Hsla,
    pub placeholder_bg: Hsla,
    pub placeholder_fg: Hsla,
    pub header_fg: Hsla,
    pub header_muted: Hsla,
    pub surface: Hsla,
    pub card_border: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub accent: Hsla,
    pub is_dark: bool,
}

impl PdfStyle {
    fn popover_shadow(self) -> Vec<BoxShadow> {
        vec![
            BoxShadow::new(
                px(0.),
                px(8.),
                hsla(0., 0., 0., if self.is_dark { 0.42 } else { 0.10 }),
            )
            .blur_radius(px(20.))
            .spread_radius(px(-4.)),
            BoxShadow::new(
                px(0.),
                px(2.),
                hsla(0., 0., 0., if self.is_dark { 0.24 } else { 0.04 }),
            )
            .blur_radius(px(5.)),
        ]
    }

    fn page_shadow(self) -> Vec<BoxShadow> {
        vec![
            BoxShadow::new(
                px(0.),
                px(4.),
                hsla(0., 0., 0., if self.is_dark { 0.46 } else { 0.09 }),
            )
            .blur_radius(px(14.))
            .spread_radius(px(-2.)),
            BoxShadow::new(
                px(0.),
                px(1.),
                hsla(0., 0., 0., if self.is_dark { 0.28 } else { 0.06 }),
            )
            .blur_radius(px(3.)),
        ]
    }

    fn accent_tint(self) -> Hsla {
        Hsla {
            a: if self.is_dark { 0.22 } else { 0.14 },
            ..self.accent
        }
    }
}

/// A highlight to draw on the PDF, located by its quote. The host derives these from
/// its own store (e.g. the markdown blocks that link this PDF) and hands them to the
/// viewer via [`PdfView::set_highlights`]; the viewer finds the quote with the text
/// layer and draws a translucent box over each line it spans. (`markup` feature.)
#[derive(Clone)]
pub struct Highlight {
    /// A note can share this anchor with an independently removable fill.
    pub has_note: bool,
    /// Whether this highlight is linked to at least one canvas excerpt node.
    pub has_canvas: bool,
    pub selected: bool,
    /// Host identifier, echoed back on click (e.g. to jump to the source note).
    pub id: u64,
    /// 0-based page the quote is on.
    pub page: usize,
    /// The quoted text to locate (matched case- and whitespace-insensitively).
    pub quote: String,
    /// Which occurrence on the page (0-based), for a quote that repeats.
    pub occurrence: usize,
    /// Fill color; drawn translucent.
    pub color: Hsla,
    /// An **area (image-region) highlight**: a normalized page rect drawn
    /// directly — no text layer involved, so it works on scans and figures.
    /// When set, `quote`/`occurrence` are not used for locating.
    pub region: Option<NormRect>,
    /// Pre-computed normalized line/content rects (e.g. from box-selection of
    /// effective content). When non-empty, drawn directly instead of re-locating `quote`.
    pub rects: Vec<NormRect>,
}

enum TextSlot {
    Loading,
    Ready(PageText),
    Failed,
}

#[derive(Default)]
struct SearchResults {
    // Cumulative end offsets in document order. No per-hit allocation off screen.
    ends: Vec<usize>,
    rects: std::collections::HashMap<usize, Arc<Vec<Vec<NormRect>>>>,
    pending_jump: Option<usize>,
}

impl SearchResults {
    fn len(&self) -> usize {
        self.ends.last().copied().unwrap_or(0)
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn start(&self, page: usize) -> usize {
        if page == 0 { 0 } else { self.ends[page - 1] }
    }

    fn page(&self, index: usize) -> usize {
        self.ends.partition_point(|&end| end <= index)
    }
}

/// A question on this document. The index is in the host's full question list.
pub struct QuestionMark {
    pub index: usize,
    pub page: usize,
    pub rects: Vec<NormRect>,
}

/// Localized labels supplied at creation and on locale changes.
pub struct PdfStrings {
    pub search_placeholder: &'static str,
    pub searching: &'static str,
    pub highlight: &'static str,
    pub highlighter: &'static str,
    pub clear: &'static str,
    pub add_note: &'static str,
    pub copy: &'static str,
    pub save_text: &'static str,
    pub cancel_edit: &'static str,
    pub translate: &'static str,
    pub recognize: &'static str,
    pub ask_ai: &'static str,
    pub send_to_canvas: &'static str,
    pub add_bookmark: &'static str,
    pub remove_bookmark: &'static str,
    pub bookmark_page: &'static str,
    pub unbookmark_page: &'static str,
    pub prev_page: &'static str,
    pub next_page: &'static str,
    pub page_jump_tip: &'static str,
    pub zoom_out: &'static str,
    pub fit_page: &'static str,
    pub two_page: &'static str,
    pub continuous: &'static str,
    pub zoom_in: &'static str,
    pub actual_size: &'static str,
    pub prev_match: &'static str,
    pub next_match: &'static str,
    pub close_find: &'static str,
    pub scroll_top: &'static str,
    pub scroll_bottom: &'static str,
    pub no_outline: &'static str,
    pub no_bookmarks: &'static str,
    pub all_pages: &'static str,
    pub bookmarks: &'static str,
    pub outline: &'static str,
    pub annotations: &'static str,
    pub annotations_count: fn(usize) -> String,
    pub open_failed: &'static str,
    pub loading: &'static str,
    pub page_number: fn(usize) -> String,
    pub err_read: fn(&dyn std::fmt::Display) -> String,
    pub err_open: fn(&dyn std::fmt::Display) -> String,
}

/// Events emitted by [`PdfView`] for the host pane to handle.
pub enum PdfEvent {
    EditModeChanged,
    EditFailed(String),
    SaveParagraph {
        paragraph: Arc<folio_pdf::edit::Paragraph>,
        text: String,
    },
    LockChanged,
    LoadFailed,
    HighlightClicked {
        id: u64,
        #[allow(dead_code)]
        double_click: bool,
        anchor: gpui::Point<gpui::Pixels>,
    },
    CanvasBadgeClicked {
        id: u64,
    },
    CreateAnnotation {
        page: usize,
        quote: String,
        occurrence: usize,
        rects: Vec<NormRect>,
        region: Option<NormRect>,
        color: SharedString,
        comment_anchor: Option<gpui::Point<gpui::Pixels>>,
    },
    ClearHighlights {
        page: usize,
        erase_rects: Vec<NormRect>,
        box_rect: Option<NormRect>,
    },
    RecognizeSelection {
        page: usize,
        image: Arc<RenderImage>,
        region: NormRect,
        anchor: gpui::Point<gpui::Pixels>,
    },
    TranslateSelection {
        text: String,
        anchor: gpui::Point<gpui::Pixels>,
    },
    AskAi {
        text: String,
        page: usize,
        rects: Vec<NormRect>,
        anchor: gpui::Point<gpui::Pixels>,
    },
    QuestionClicked {
        index: usize,
        anchor: gpui::Point<gpui::Pixels>,
    },
    SendToCanvas {
        page: usize,
        quote: String,
        occurrence: usize,
        rects: Vec<NormRect>,
        region: Option<NormRect>,
    },
    BookmarkToggled {
        page: usize,
        bookmarked: bool,
    },
    /// User double-clicked a point on a page (`page` is 1-based, coordinates in PDF points from top-left).
    DoubleClicked {
        page: usize,
        x_pt: f64,
        y_pt: f64,
    },
}

/// Construct with [`PdfView::new`] inside `cx.new`; it loads and measures the file
/// off-thread. Render the resulting `Entity<PdfView>` like any child view. Call
/// [`release`](PdfView::release) before dropping it (e.g. when its tab closes) to
/// free the atlas textures gpui won't free on plain drop.
pub struct PdfView {
    questions: std::collections::HashMap<usize, Vec<QuestionMark>>,
    style: fn() -> PdfStyle,
    strings: PdfStrings,
    /// The parsed PDF (shared with the background render tasks); `None` until the
    /// off-thread load finishes.
    pdf: Option<Arc<Document>>,
    /// The raw file bytes, kept so an encrypted PDF can be retried with a password
    /// without re-reading the file. `None` until the load reads them.
    bytes: Option<Arc<Vec<u8>>>,
    /// The PDF is encrypted and not yet unlocked — the host shows a password prompt
    /// and calls [`PdfView::unlock`] instead of rendering the viewer.
    locked: bool,
    /// The most recent [`PdfView::unlock`] used a wrong password — drives the
    /// prompt's "incorrect password" message; cleared on the next attempt.
    unlock_failed: bool,
    /// A terminal read/parse failure — the viewer renders this message
    /// instead of sitting on "Loading PDF…" forever.
    load_error: Option<SharedString>,
    /// `(width, height)` in points per page — drives page-slot sizing.
    dims: Vec<(f32, f32)>,
    page_tops: PageTops,
    mounted: std::ops::Range<usize>,
    text_lru: std::collections::VecDeque<usize>,
    /// Per-page render state; only pages near the viewport hold a bitmap.
    pages: Vec<Slot>,
    workers: Vec<raster::Worker>,
    resident_pages: std::ops::Range<usize>,
    /// Low-resolution page previews are generated only for visible thumbnail rows.
    thumbnails: std::collections::HashMap<usize, Arc<RenderImage>>,
    thumbnail_worker: Option<raster::Worker>,
    thumbnail_scroll: ScrollHandle,
    thumbnail_scrollbar_drag: Option<f32>,
    /// Bookmarked 0-based page indices, persisted by the host.
    bookmarks: BTreeSet<usize>,
    bookmark_scroll: ScrollHandle,
    bookmark_scrollbar_drag: Option<f32>,
    /// Shared-element sliding indicator state for the sidebar header tabs.
    outline_tab_selection: SharedSelectionIndicator<OutlineMode>,
    /// Optional host-provided renderer for the 4th sidebar tab (annotations).
    annotations_renderer: Option<std::rc::Rc<dyn Fn(&mut Window, &mut gpui::App) -> gpui::AnyElement>>,
    /// Number of annotation notes shown in the sidebar header when active.
    annotation_count: usize,
    document_generation: u64,
    scroll: ScrollHandle,
    /// Left page of a horizontal pair. None keeps the continuous column.
    spread: Option<usize>,
    /// Whether the first loaded multi-page document starts in two-page spread mode.
    default_two_page: bool,
    turn: Option<PageSlide>,
    /// While the scrollbar thumb is being dragged: the pointer's vertical offset (px)
    /// from the thumb's top at grab time, so the thumb tracks the cursor. `None` when
    /// not dragging the scrollbar.
    scrollbar_drag: Option<f32>,
    /// Active right-button pan drag `(start_mouse_pos, start_scroll_offset)`.
    pan_drag: Option<(gpui::Point<gpui::Pixels>, gpui::Point<gpui::Pixels>)>,
    /// Active zoom-to-fit mode: re-fits on every viewport resize until a
    /// manual zoom clears it.
    fit: Option<FitMode>,
    /// Viewport size the fit was last computed for (so a resize re-fits once).
    fit_viewport: (f32, f32),
    /// On-screen zoom factor (1.0 = base width). Affects layout and render scale.
    zoom: f32,
    /// Bumped whenever the render scale changes. Visible pages with an older
    /// `image_gen` re-render; in-flight renders from an older generation are
    /// discarded so a stale-scale bitmap never lands.
    generation: u64,
    /// Painted bitmaps awaiting a `drop_image` (which needs a `Window`); drained at
    /// the top of `ensure_window`. Used when a fresh bitmap replaces an old one.
    pending_drops: Vec<Arc<RenderImage>>,
    /// `Some` while the page-number field is being edited (the typed digits).
    page_input: Option<String>,
    /// Accumulated smooth-scroll (trackpad) delta over the page-nav hotzone.
    page_wheel_accum: f32,
    focus: FocusHandle,
    /// The document outline (bookmarks), extracted once on load; empty if the PDF
    /// has none. Drives the collapsible tree view inside the left outline panel.
    outline: Vec<OutlineItem>,
    outline_tree: Vec<PdfOutlineNode>,
    outline_sizes: Vec<usize>,
    /// Whether the unified left-hand outline panel (directory + thumbnails) is open.
    outline_open: bool,
    /// Active sub-view inside the left-hand outline panel.
    outline_mode: OutlineMode,
    /// Collapsed parent outline item indices in the directory tree.
    collapsed_outline: std::collections::BTreeSet<usize>,
    /// Scroll handle for the directory outline tree.
    toc_scroll: ScrollHandle,
    /// Active drag grab offset for the directory outline scrollbar thumb.
    toc_scrollbar_drag: Option<f32>,
    /// Current width of the left-hand outline panel in logical pixels.
    toc_width: f32,
    /// Active drag state `(start_x, start_width)` while resizing the outline panel.
    toc_drag: Option<(f32, f32)>,
    /// Per-page clickable link annotations (internal page jumps + external URIs),
    /// extracted once on load. Overlaid as transparent click targets on each page.
    links: Vec<Vec<PdfLink>>,
    /// Highlights to draw, provided by the host.
    highlights: std::collections::HashMap<usize, Vec<Highlight>>,
    contours: std::collections::HashMap<u64, (bool, Arc<Vec<SilhouetteContour>>)>,
    /// Per-page extracted text layer, built lazily for pages with highlights.
    page_text: std::collections::HashMap<usize, TextSlot>,
    /// In-progress drag selection (with sticky column/line tracking).
    sel_drag: Option<DragSelection>,
    /// Whether the current drag (`sel_drag`) is a rectangular box selection (`Alt`+drag or blank drag).
    box_drag: bool,
    /// A completed selection, available until dismissed or acted on.
    text_sel: Option<TextSelection>,
    text_edit: Option<text_edit::EditMode>,
    /// Host-supplied highlight colors `(label, fill)`; the picker shows these and the
    /// label is echoed back on create. Empty → a single default yellow.
    palette: Vec<(SharedString, Hsla)>,
    /// Index into `palette` for new highlights.
    active_color: usize,
    /// Whether the color picker dropdown is showing.
    palette_open: bool,
    /// Page whose highlights are briefly flashing (after a jump from a note), if any.
    flash: Option<usize>,
    /// Bumped on each reveal; the deferred clear no-ops if a newer flash superseded it.
    flash_gen: u64,
    /// A reveal requested before the document finished loading; applied once it does.
    pending_reveal: Option<usize>,
    /// Temporary SyncTeX forward-search highlights `(0-based page, normalized rects)`.
    synctex_highlight: Option<(usize, Vec<NormRect>)>,
    synctex_gen: u64,
    pending_synctex: Option<(usize, Vec<(f64, f64, f64, f64)>)>,
    /// Whether the find-in-PDF bar is open.
    search_open: bool,
    /// The current search query (edited in the find bar).
    search_query: String,
    search_input: Entity<InputState>,
    _search_subscription: Subscription,
    /// Matches across the document, in reading order (page, then top-to-bottom).
    matches: SearchResults,
    search_text: Vec<Option<Arc<str>>>,
    search_task: Option<gpui::Task<()>>,
    searching: bool,
    /// Index into `matches` of the focused match (the one ↑/↓/Enter cycle through).
    current_match: Option<usize>,
}

impl PdfView {
    /// Create a viewer for `path`, kicking off the off-thread read + parse + measure.
    pub fn new(
        path: PathBuf,
        style: fn() -> PdfStyle,
        strings: PdfStrings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(strings.search_placeholder)
        });
        let search_subscription = cx.subscribe(
            &search_input,
            |this, input, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    this.search_query = input.read(cx).value().to_string();
                    this.on_search_query_changed(cx);
                }
                InputEvent::PressEnter { shift, .. } => {
                    if *shift {
                        this.prev_match(cx);
                    } else {
                        this.next_match(cx);
                    }
                }
                _ => {}
            },
        );
        cx.spawn(async move |this, cx| {
            // Read the file off-thread, keep the bytes (so an encrypted PDF can be
            // retried with a password without re-reading), then parse + measure.
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let bytes = Arc::new(std::fs::read(path).map_err(|e| e.to_string())?);
                    Ok::<_, String>((bytes.clone(), prepare(bytes, "")))
                })
                .await;
            let (bytes, prepared) = match loaded {
                Ok(x) => x,
                Err(e) => {
                    log::error!("read pdf: {e}");
                    let _ = this.update(cx, |this, cx| {
                        this.fail_load((this.strings.err_read)(&e), cx);
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.bytes = Some(bytes);
                match prepared {
                    Ok(p) => this.install_document(p, cx),
                    // Encrypted: hold for the host to prompt + call `unlock`.
                    Err(LoadError::Locked) => {
                        this.locked = true;
                        cx.emit(PdfEvent::LockChanged);
                        cx.notify();
                    }
                    Err(LoadError::Other(e)) => {
                        log::error!("parse pdf: {e}");
                        this.fail_load((this.strings.err_open)(&e), cx);
                    }
                }
            });
        })
        .detach();

        Self {
            style,
            strings,
            questions: Default::default(),
            pdf: None,
            bytes: None,
            locked: false,
            unlock_failed: false,
            load_error: None,
            dims: Vec::new(),
            page_tops: PageTops::default(),
            mounted: 0..0,
            text_lru: Default::default(),
            pages: Vec::new(),
            workers: Vec::new(),
            resident_pages: 0..0,
            thumbnails: Default::default(),
            thumbnail_worker: None,
            thumbnail_scroll: ScrollHandle::new(),
            thumbnail_scrollbar_drag: None,
            bookmarks: BTreeSet::new(),
            bookmark_scroll: ScrollHandle::new(),
            bookmark_scrollbar_drag: None,
            outline_tab_selection: SharedSelectionIndicator::default(),
            annotations_renderer: None,
            annotation_count: 0,
            document_generation: 0,
            scroll: ScrollHandle::new(),
            spread: None,
            default_two_page: false,
            turn: None,
            scrollbar_drag: None,
            pan_drag: None,
            fit: Some(FitMode::Page),
            fit_viewport: (0.0, 0.0),
            zoom: 1.0,
            generation: 0,
            pending_drops: Vec::new(),
            page_input: None,
            page_wheel_accum: 0.0,
            focus: cx.focus_handle(),
            outline: Vec::new(),
            outline_tree: Vec::new(),
            outline_sizes: Vec::new(),
            outline_open: false,
            outline_mode: OutlineMode::from_stored(LAST_OUTLINE_MODE.load(Ordering::Relaxed)),
            collapsed_outline: std::collections::BTreeSet::new(),
            toc_scroll: ScrollHandle::new(),
            toc_scrollbar_drag: None,
            toc_width: 244.0,
            toc_drag: None,
            links: Vec::new(),
            highlights: Default::default(),
            contours: Default::default(),
            page_text: std::collections::HashMap::new(),
            text_sel: None,
            text_edit: None,
            sel_drag: None,
            box_drag: false,
            palette: Vec::new(),
            active_color: 0,
            palette_open: false,
            flash: None,
            flash_gen: 0,
            pending_reveal: None,
            synctex_highlight: None,
            synctex_gen: 0,
            pending_synctex: None,
            search_open: false,
            search_query: String::new(),
            search_input,
            _search_subscription: search_subscription,
            matches: SearchResults::default(),
            search_text: Vec::new(),
            search_task: None,
            searching: false,
            current_match: None,
        }
    }

    pub fn set_questions(&mut self, questions: Vec<QuestionMark>, cx: &mut Context<Self>) {
        self.questions.clear();
        for q in questions {
            self.questions.entry(q.page).or_default().push(q);
        }
        cx.notify();
    }

    pub fn refresh_locale(&mut self, strings: PdfStrings, window: &mut Window, cx: &mut Context<Self>) {
        self.strings = strings;
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder(self.strings.search_placeholder, window, cx);
        });
        cx.notify();
    }

    pub fn set_two_page(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.default_two_page = enabled;
        if self.dims.is_empty() {
            cx.notify();
            return;
        }
        let page = self.current_page_index();
        let next = if enabled && self.dims.len() >= 2 {
            Some(page.min(self.dims.len() - 2))
        } else {
            None
        };
        if self.spread == next {
            return;
        }
        self.spread = next;
        self.turn = None;
        self.page_input = None;
        self.page_wheel_accum = 0.;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.fit = Some(FitMode::Page);
        self.apply_fit(page, cx);
        self.go_to_page(page, cx);
    }

    /// Store a freshly parsed document + its measurements and clear the lock — the
    /// shared tail of the initial load, a successful [`PdfView::unlock`], and
    /// [`PdfView::replace_bytes`].
    fn install_document(&mut self, prepared: Prepared, cx: &mut Context<Self>) {
        let n = prepared.dims.len();
        let initial_load = self.document_generation == 0;
        if self.text_edit.is_some() {
            self.discard_draft();
            self.text_edit = Some(Default::default());
        }
        self.document_generation = self.document_generation.wrapping_add(1);
        self.generation = self.generation.wrapping_add(1);
        self.pdf = Some(prepared.doc);
        self.workers.clear();
        self.dims = prepared.dims;
        self.page_tops = PageTops::new(&self.dims, self.page_width());
        self.contours.clear();
        self.text_lru.clear();
        self.spread = resolve_spread(self.spread, self.default_two_page, initial_load, n);
        self.turn = None;
        self.outline = prepared.toc;
        self.outline_tree = build_outline_tree(&self.outline);
        self.outline_sizes.resize(self.outline.len(), 0);
        for node in &self.outline_tree {
            node.measure(&self.collapsed_outline, &mut self.outline_sizes);
        }
        self.links = prepared.links;
        self.pending_drops
            .extend(self.thumbnails.drain().map(|(_, image)| image));
        self.thumbnail_worker = None;
        // Page slots: on the initial load, empty ones (the next render's
        // `ensure_window` rasterizes the visible window). On a replace_bytes
        // reload, KEEP the old bitmaps and bump the generation instead — the
        // stale page paints until its crisp replacement lands, the same
        // no-blanking swap zoom and quality changes use (blanking every slot
        // flashed the whole viewer black on each form-field write).
        if self.pages.len() != n {
            self.resident_pages = 0..0;
            for slot in std::mem::replace(&mut self.pages, vec![Slot::default(); n]) {
                if let Some(arc) = slot.image {
                    self.pending_drops.push(arc);
                }
            }
        }
        // Stale text layers would locate highlights against the old bytes.
        {
            self.page_text.clear();
            self.sel_drag = None;
            self.text_sel = None;
        }
        self.search_text = vec![None; n];
        self.on_search_query_changed(cx);
        // Raw bytes are only needed to retry password decryption while locked.
        self.bytes = None;
        self.locked = false;
        self.unlock_failed = false;
        if self.fit.is_some() {
            self.fit_viewport = (0.0, 0.0);
            self.apply_fit(self.current_page_index(), cx);
        }
        cx.emit(PdfEvent::LockChanged);
        cx.notify();
        // A note→PDF jump that arrived before the document loaded: apply it now.
        if let Some(p) = self.pending_reveal.take() {
            self.flash_to_page(p, cx);
        }
        if let Some((page, rects)) = self.pending_synctex.take() {
            self.flash_synctex_rects(page, rects, cx);
        }
    }

    /// Swap in a new version of the document — keeping the scroll position, zoom, and view state.
    /// Re-parses off-thread; pages re-render as they come back on screen.
    #[allow(dead_code)]
    pub fn replace_bytes(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let bytes = Arc::new(bytes);
        self.bytes = Some(bytes.clone());
        cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_executor()
                .spawn(async move { prepare(bytes, "") })
                .await;
            let _ = this.update(cx, |this, cx| match prepared {
                Ok(p) => this.install_document(p, cx),
                Err(e) => log::error!("replace pdf bytes: {e:?}"),
            });
        })
        .detach();
    }

    /// Whether the PDF is encrypted and awaiting a password — the host should show a
    /// prompt and call [`PdfView::unlock`] rather than rendering the viewer.
    #[allow(dead_code)]
    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// Whether the most recent [`PdfView::unlock`] used a wrong password.
    #[allow(dead_code)]
    pub fn unlock_failed(&self) -> bool {
        self.unlock_failed
    }

    /// Retry an encrypted PDF (see [`PdfView::is_locked`]) with `password`, reusing
    /// the bytes already read. Success renders the viewer; a wrong password sets
    /// [`PdfView::unlock_failed`] and leaves it locked. Emits [`PdfEvent::LockChanged`]
    /// either way so a host's password prompt can react.
    #[allow(dead_code)]
    pub fn unlock(&mut self, password: String, cx: &mut Context<Self>) {
        let Some(bytes) = self.bytes.clone() else {
            return;
        };
        self.unlock_failed = false;
        cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_executor()
                .spawn(async move { prepare(bytes, &password) })
                .await;
            let _ = this.update(cx, |this, cx| match prepared {
                Ok(p) => this.install_document(p, cx),
                Err(LoadError::Locked) => {
                    this.unlock_failed = true;
                    cx.emit(PdfEvent::LockChanged);
                    cx.notify();
                }
                Err(LoadError::Other(e)) => {
                    // Not a wrong password — e.g. an unsupported encryption
                    // handler discovered at unlock time. Terminal: swap the
                    // prompt for the error pane.
                    log::error!("unlock pdf: {e}");
                    this.locked = false;
                    this.fail_load(format!("Couldn’t open the PDF: {e}"), cx);
                    cx.emit(PdfEvent::LockChanged);
                }
            });
        })
        .detach();
    }

    /// Record a terminal load failure (the message renders in the viewer) and
    /// tell the host.
    fn fail_load(&mut self, msg: String, cx: &mut Context<Self>) {
        self.load_error = Some(msg.into());
        cx.emit(PdfEvent::LoadFailed);
        cx.notify();
    }

    /// The terminal read/parse failure shown in place of the viewer, if any.
    #[allow(dead_code)]
    pub fn load_error(&self) -> Option<&SharedString> {
        self.load_error.as_ref()
    }

    pub fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discard_draft();
        self.text_edit = None;
        self.document_generation = self.document_generation.wrapping_add(1);
        self.search_task = None;
        self.workers.clear();
        self.resident_pages = 0..0;
        for arc in std::mem::take(&mut self.pending_drops) {
            cx.drop_image(arc, Some(window));
        }
        for slot in std::mem::take(&mut self.pages) {
            if let Some(arc) = slot.image {
                cx.drop_image(arc, Some(window));
            }
        }
        self.thumbnail_worker = None;
        for (_, thumbnail) in self.thumbnails.drain() {
            cx.drop_image(thumbnail, Some(window));
        }
    }

    /// Free the viewer's GPU textures but **keep** its rendered page bitmaps —
    /// for a host moving this view to a different window (e.g. a tab drag). The
    /// old window's textures are released now; the kept bitmaps re-upload
    /// wherever the view next paints, so its pages appear there immediately,
    /// with scroll, zoom, and (for an encrypted file) the unlocked state intact.
    #[allow(dead_code)]
    pub fn detach_textures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for arc in std::mem::take(&mut self.pending_drops) {
            cx.drop_image(arc, Some(window));
        }
        for slot in &self.pages {
            if let Some(arc) = &slot.image {
                cx.drop_image(arc.clone(), Some(window));
            }
        }
    }

    /// Set the zoom factor (clamped), keeping the current page in view. Visible pages
    /// re-render crisp at the new scale; their current bitmaps stay on screen
    /// (rescaled) until the fresh ones land, so nothing blanks.
    pub fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.turn = None;
        // A manual zoom takes over from any active fit mode.
        self.fit = None;
        self.apply_zoom(zoom, cx);
    }

    fn apply_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        let min = if self.spread.is_some() { 0.05 } else { MIN_ZOOM };
        let z = zoom.clamp(min, MAX_ZOOM);
        if (z - self.zoom).abs() < 0.001 {
            return;
        }
        let anchor = self.current_page_index();
        self.zoom = z;
        self.page_tops = PageTops::new(&self.dims, self.page_width());
        self.contours.clear();
        self.generation = self.generation.wrapping_add(1);
        if self.spread.is_none() {
            self.go_to_page(anchor, cx);
        }
        cx.notify();
    }

    /// Fit the whole current page inside the viewport (both axes). Sticky: re-fits
    /// as the viewer resizes, until a manual zoom (buttons, ⌘±/⌘0, [`set_zoom`])
    /// takes over.
    ///
    /// [`set_zoom`]: Self::set_zoom
    pub fn fit_page(&mut self, cx: &mut Context<Self>) {
        self.fit = Some(FitMode::Page);
        self.apply_fit(self.current_page_index(), cx);
        cx.notify();
    }

    /// Compute + apply the zoom for the active fit mode against the current
    /// viewport. No-op before first layout (render re-applies once bounds are
    /// known) or with no fit active.
    fn apply_fit(&mut self, page: usize, cx: &mut Context<Self>) {
        let Some(FitMode::Page) = self.fit else {
            return;
        };
        if self.dims.is_empty() {
            return;
        }
        let vp = self.scroll.bounds().size;
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        if vw <= 1.0 || vh <= 1.0 {
            return;
        }
        self.fit_viewport = (vw, vh);
        if let Some(left) = self.spread {
            let height = display_height(self.dims[left], PAGE_WIDTH)
                .max(display_height(self.dims[left + 1], PAGE_WIDTH));
            let width_fit = (vw - PAGE_GAP - 2.0 * PAGE_PAD_Y) / (2.0 * PAGE_WIDTH);
            let height_fit = (vh - 2.0 * PAGE_PAD_Y) / height;
            self.apply_zoom(width_fit.min(height_fit), cx);
            return;
        }
        let avail_w = (vw - SCROLLBAR_W - 6.0).max(50.0);
        let (pw, ph) = self
            .dims
            .get(page)
            .copied()
            .filter(|(w, h)| *w > 0.0 && *h > 0.0)
            .unwrap_or((612.0, 792.0));
        let avail_h = (vh - 2.0 * PAGE_PAD_Y).max(50.0);
        let zoom = (avail_h / (PAGE_WIDTH * (ph / pw))).min(avail_w / PAGE_WIDTH);
        self.apply_zoom(zoom, cx);
    }

    /// Zoom in one step.
    pub fn zoom_in(&mut self, cx: &mut Context<Self>) {
        self.set_zoom(self.zoom * ZOOM_STEP, cx);
    }

    /// Zoom out one step.
    pub fn zoom_out(&mut self, cx: &mut Context<Self>) {
        self.set_zoom(self.zoom / ZOOM_STEP, cx);
    }

    /// Reset zoom to 100%.
    pub fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        self.set_zoom(1.0, cx);
    }

    /// Scroll so page `index` (0-based, clamped) is at the top of the viewport.
    pub fn go_to_page(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.dims.is_empty() {
            return;
        }
        let i = index.min(self.dims.len() - 1);
        // The destination may not be mounted. Match ScrollStrategy::Top in
        // content coordinates, retaining the outer padding on the first page.
        if self.spread.is_some() {
            let next = i.min(self.dims.len() - 2);
            self.turn = None;
            self.spread = Some(next);
            self.scroll.set_offset(point(px(0.), px(0.)));
            self.apply_fit(next, cx);
        } else {
            let top = if i == 0 { 0. } else { self.page_tops.0[i] };
            self.scroll.set_offset(point(px(0.), px(-top)));
        }
        cx.notify();
    }

    pub fn flash_to_page(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.dims.is_empty() {
            self.pending_reveal = Some(index);
            return;
        }
        let i = index.min(self.dims.len() - 1);
        self.go_to_page(i, cx);
        self.flash = Some(i);
        self.flash_gen = self.flash_gen.wrapping_add(1);
        let token = self.flash_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1400))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.flash_gen == token {
                    this.flash = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Highlight a SyncTeX target rectangle (PDF points from top-left, 1-based `page_1based`)
    /// and scroll it into view.
    #[allow(dead_code)]
    pub fn flash_synctex_rect(
        &mut self,
        page_1based: usize,
        x_pt: f64,
        y_pt: f64,
        w_pt: f64,
        h_pt: f64,
        cx: &mut Context<Self>,
    ) {
        self.flash_synctex_rects(page_1based, vec![(x_pt, y_pt, w_pt, h_pt)], cx);
    }

    /// Highlight one or more SyncTeX target rectangles on `page_1based` (e.g., all wrapped
    /// visual lines of a source line or a multi-line selection) and scroll the topmost rect
    /// into view.
    pub fn flash_synctex_rects(
        &mut self,
        page_1based: usize,
        rects_pt: Vec<(f64, f64, f64, f64)>,
        cx: &mut Context<Self>,
    ) {
        if rects_pt.is_empty() {
            return;
        }
        if self.dims.is_empty() {
            self.pending_synctex = Some((page_1based, rects_pt));
            return;
        }
        let idx = page_1based.saturating_sub(1).min(self.dims.len() - 1);
        let (pw, ph) = self.dims[idx];
        let pw = (pw as f64).max(1.0);
        let ph = (ph as f64).max(1.0);
        let rects: Vec<NormRect> = rects_pt
            .into_iter()
            .map(|(x_pt, y_pt, w_pt, h_pt)| {
                let x = (x_pt / pw).clamp(0.0, 1.0) as f32;
                let y = (y_pt / ph).clamp(0.0, 1.0) as f32;
                let w = (w_pt / pw).clamp(0.02, (1.0 - x as f64).max(0.02)) as f32;
                let h = (h_pt / ph).clamp(0.012, (1.0 - y as f64).max(0.012)) as f32;
                NormRect { x, y, w, h }
            })
            .collect();
        let top_y = rects
            .iter()
            .map(|r| r.y)
            .fold(f32::INFINITY, f32::min)
            .clamp(0.0, 1.0);

        self.go_to_page(idx, cx);
        let disp_h = display_height(self.dims[idx], self.page_width());
        let vp_h = f32::from(self.scroll.bounds().size.height);
        let target_in_page = top_y * disp_h;
        if vp_h > 0.0 && target_in_page > vp_h * 0.3 {
            let mut offset = self.scroll.offset();
            offset.y = px(f32::from(offset.y) - (target_in_page - vp_h * 0.3));
            self.scroll.set_offset(offset);
        }

        self.synctex_highlight = Some((idx, rects));
        self.synctex_gen = self.synctex_gen.wrapping_add(1);
        let token = self.synctex_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1800))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.synctex_gen == token {
                    this.synctex_highlight = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Whether the unified left-hand outline panel is currently open.
    pub fn is_outline_open(&self) -> bool {
        self.outline_open
    }

    /// Set the bookmarked 0-based page indices from the host's persistent store.
    pub fn set_bookmarks(
        &mut self,
        pages: impl IntoIterator<Item = usize>,
        cx: &mut Context<Self>,
    ) {
        self.bookmarks = pages.into_iter().collect();
        if self.thumbnails_visible() {
            self.ensure_thumbnails(cx);
        }
        cx.notify();
    }

    /// Whether a 0-based page index is currently bookmarked.
    pub fn is_page_bookmarked(&self, page: usize) -> bool {
        self.bookmarks.contains(&page)
    }

    /// Toggle the bookmark on a 0-based page index and notify the host.
    pub fn toggle_page_bookmark(&mut self, page: usize, cx: &mut Context<Self>) {
        if page >= self.dims.len() {
            return;
        }
        let bookmarked = if self.bookmarks.remove(&page) {
            false
        } else {
            self.bookmarks.insert(page);
            true
        };
        cx.emit(PdfEvent::BookmarkToggled { page, bookmarked });
        if self.thumbnails_visible() {
            self.ensure_thumbnails(cx);
        }
        cx.notify();
    }

    /// Toggle the bookmark on the currently visible page.
    pub fn toggle_current_page_bookmark(&mut self, cx: &mut Context<Self>) {
        let page = self.current_page_index();
        self.toggle_page_bookmark(page, cx);
    }

    /// Attach a host-provided renderer for the 4th sidebar tab (annotations).
    pub fn set_annotations_panel(
        &mut self,
        renderer: impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyElement + 'static,
        count: usize,
        cx: &mut Context<Self>,
    ) {
        self.annotations_renderer = Some(std::rc::Rc::new(renderer));
        self.annotation_count = count;
        cx.notify();
    }

    /// Update the annotation note count and refresh the annotations sidebar tab.
    pub fn set_annotation_count(&mut self, count: usize, cx: &mut Context<Self>) {
        self.annotation_count = count;
        cx.notify();
    }

    /// Switch the active left sidebar view and remember the choice.
    pub fn set_outline_mode(&mut self, mode: OutlineMode, cx: &mut Context<Self>) {
        if mode == OutlineMode::Annotations && self.annotations_renderer.is_none() {
            return;
        }
        if self.outline_mode == mode {
            return;
        }
        self.outline_mode = mode;
        LAST_OUTLINE_MODE.store(mode.to_stored(), Ordering::Relaxed);
        if self.thumbnails_visible() {
            self.ensure_thumbnails(cx);
        }
        cx.notify();
    }

    /// Toggle the unified left-hand outline panel (pages, bookmarks, directory, annotations).
    pub fn toggle_outline(&mut self, cx: &mut Context<Self>) {
        self.outline_open = !self.outline_open;
        if self.outline_open {
            self.outline_tab_selection.reset();
            if self.thumbnails_visible() {
                self.ensure_thumbnails(cx);
            }
        }
        cx.notify();
    }

    /// Whether the find-in-PDF bar is currently open.
    pub fn is_search_open(&self) -> bool {
        self.search_open
    }

    /// Focus the PDF viewer so keyboard shortcuts work immediately.
    pub fn focus_viewer(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    pub fn has_outline(&self) -> bool {
        !self.outline.is_empty()
    }

    fn turn_with_wheel(&mut self, ev: &gpui::ScrollEvent, cx: &mut Context<Self>) {
        if matches!(ev.touch_phase, gpui::TouchPhase::Ended) {
            self.page_wheel_accum = 0.;
            return;
        }
        match wheel_page_step(ev.delta, &mut self.page_wheel_accum) {
            1 => self.next_page(cx),
            -1 => self.prev_page(cx),
            _ => {}
        }
    }

    /// Go to the next page.
    pub fn next_page(&mut self, cx: &mut Context<Self>) {
        self.step_page(1, cx);
    }

    /// Go to the previous page.
    pub fn prev_page(&mut self, cx: &mut Context<Self>) {
        self.step_page(-1, cx);
    }

    fn step_page(&mut self, step: isize, cx: &mut Context<Self>) {
        let current = self.current_page_index();
        let next = current.saturating_add_signed(step);
        if self.spread.is_none() || self.fit.is_none() || cx.reduce_motion() {
            self.go_to_page(next, cx);
            return;
        }
        if next == current || next + 1 >= self.dims.len() {
            return;
        }
        let started = std::time::Instant::now();
        let from = self.turn.as_ref().map_or(current as f32, |slide| {
            slide.position(current, started)
        });
        self.go_to_page(next, cx);
        // Retarget from the current frame. Skip the chase during fast wheel bursts.
        if (from - next as f32).abs() <= 2. {
            self.turn = Some(PageSlide { started, from });
        }
    }

    /// Scroll to the very bottom of the document.
    pub fn scroll_to_bottom(&mut self, cx: &mut Context<Self>) {
        if self.dims.is_empty() {
            return;
        }
        let max_y = f32::from(self.scroll.max_offset().y).max(0.0);
        let cur_x = self.scroll.offset().x;
        self.scroll.set_offset(point(cur_x, px(-max_y)));
        cx.notify();
    }

    /// On-screen column width at the current zoom.
    fn page_width(&self) -> f32 {
        PAGE_WIDTH * self.zoom
    }

    /// Scrollbar geometry for the current frame, or `None` when the whole document
    /// fits the viewport (no scrollbar needed) or the viewport hasn't been laid out
    /// yet. Shared by `render` (to paint the thumb) and the drag handlers (to map the
    /// pointer back to a scroll offset), so they can't disagree.
    fn scrollbar_metrics(&self) -> Option<ScrollbarMetrics> {
        if self.spread.is_some() {
            return Self::scroll_handle_metrics(&self.scroll);
        }
        if self.dims.is_empty() {
            return None;
        }
        let bounds = self.scroll.bounds();
        let viewport_h = f32::from(bounds.size.height);
        if viewport_h < 1.0 {
            return None; // not laid out yet (first frame)
        }
        let content_h = self.page_tops.0[self.dims.len()] + PAGE_PAD_Y - PAGE_GAP;
        if content_h <= viewport_h + 1.0 {
            return None; // everything fits — no scrollbar
        }
        let max_scroll = content_h - viewport_h;
        let scroll_y = f32::from(-self.scroll.offset().y).clamp(0.0, max_scroll);
        let track_h = viewport_h;
        // `.max().min()` rather than `.clamp()`: in a viewport shorter than the minimum
        // thumb, `MIN_THUMB_H > track_h` would make `clamp` panic.
        let thumb_h = (viewport_h / content_h * track_h)
            .max(MIN_THUMB_H)
            .min(track_h);
        let thumb_max_travel = (track_h - thumb_h).max(0.0);
        let thumb_top = if max_scroll > 0.0 {
            scroll_y / max_scroll * thumb_max_travel
        } else {
            0.0
        };
        Some(ScrollbarMetrics {
            track_top: f32::from(bounds.origin.y),
            track_h,
            thumb_h,
            thumb_top,
            max_scroll,
            thumb_max_travel,
        })
    }

    /// Derive scrollbar geometry from a `ScrollHandle` whose scrollable range is
    /// already tracked by GPUI (`max_offset().y`).
    fn scroll_handle_metrics(handle: &ScrollHandle) -> Option<ScrollbarMetrics> {
        let bounds = handle.bounds();
        let viewport_h = f32::from(bounds.size.height);
        if viewport_h < 1.0 {
            return None;
        }
        let max_scroll = f32::from(handle.max_offset().y).max(0.0);
        if max_scroll <= 1.0 {
            return None;
        }
        let content_h = viewport_h + max_scroll;
        let scroll_y = f32::from(-handle.offset().y).clamp(0.0, max_scroll);
        let track_h = viewport_h;
        let thumb_h = (viewport_h / content_h * track_h)
            .max(MIN_THUMB_H)
            .min(track_h);
        let thumb_max_travel = (track_h - thumb_h).max(0.0);
        let thumb_top = if max_scroll > 0.0 {
            scroll_y / max_scroll * thumb_max_travel
        } else {
            0.0
        };
        Some(ScrollbarMetrics {
            track_top: f32::from(bounds.origin.y),
            track_h,
            thumb_h,
            thumb_top,
            max_scroll,
            thumb_max_travel,
        })
    }

    /// Render a draggable overlay scrollbar for a sidebar `ScrollHandle`.
    fn render_overlay_scrollbar<D: Clone + Render + 'static>(
        &self,
        id: &'static str,
        style: &PdfStyle,
        drag_payload: D,
        handle: ScrollHandle,
        get_drag: fn(&Self) -> Option<f32>,
        set_drag: fn(&mut Self, Option<f32>),
        on_scroll_update: Option<fn(&mut Self, &mut Context<Self>)>,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<D>> {
        let m = Self::scroll_handle_metrics(&handle)?;
        let dragging = get_drag(self).is_some();
        let track_group: SharedString = format!("{id}-track").into();
        let thumb_bg = Hsla {
            a: 0.45,
            ..style.header_muted
        };
        let thumb_hover = Hsla {
            a: 0.75,
            ..style.header_muted
        };
        let handle_down = handle.clone();
        let handle_move = handle;
        Some(
            div()
                .absolute()
                .top_0()
                .right_0()
                .w(px(16.0))
                .h(px(m.track_h))
                .group(track_group.clone())
                .child(
                    div()
                        .id(id)
                        .absolute()
                        .top(px(m.thumb_top))
                        .right(px(2.0))
                        .w(px(SCROLLBAR_W - 4.0))
                        .h(px(m.thumb_h))
                        .rounded(px((SCROLLBAR_W - 4.0) / 2.0))
                        .bg(thumb_bg)
                        .when(!dragging, |s| {
                            s.opacity(0.)
                                .group_hover(track_group, |h| h.opacity(1.))
                        })
                        .hover(|h| h.bg(thumb_hover))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                if let Some(m) = Self::scroll_handle_metrics(&handle_down) {
                                    window.focus(&this.focus, cx);
                                    set_drag(
                                        this,
                                        Some(f32::from(ev.position.y) - m.track_top - m.thumb_top),
                                    );
                                }
                                cx.stop_propagation();
                            }),
                        )
                        .on_drag(drag_payload, |d, _, _, cx| {
                            cx.stop_propagation();
                            cx.new(|_| d.clone())
                        })
                        .on_drag_move(cx.listener(
                            move |this, e: &gpui::DragMoveEvent<D>, _window, cx| {
                                let Some(grab) = get_drag(this) else {
                                    return;
                                };
                                let Some(m) = Self::scroll_handle_metrics(&handle_move) else {
                                    return;
                                };
                                if m.thumb_max_travel <= 0.0 {
                                    return;
                                }
                                let pointer = f32::from(e.event.position.y);
                                let thumb_top =
                                    (pointer - m.track_top - grab).clamp(0.0, m.thumb_max_travel);
                                let scroll_y = thumb_top / m.thumb_max_travel * m.max_scroll;
                                handle_move.set_offset(point(px(0.0), px(-scroll_y)));
                                if let Some(cb) = on_scroll_update {
                                    cb(this, cx);
                                }
                                cx.notify();
                            },
                        )),
                ),
        )
    }

    /// Ignore the sliver above the reading inset after a fit or annotation jump.
    /// The raster window still covers the entire viewport, including this edge.
    fn current_page_index(&self) -> usize {
        if let Some(left) = self.spread {
            return left;
        }
        let scroll_y = f32::from(-self.scroll.offset().y);
        self.page_tops.current(scroll_y + PAGE_PAD_Y)
    }

    fn raster_window(&self) -> (usize, usize) {
        if let Some(left) = self.spread {
            let from = self.turn.as_ref().map_or(left as f32, |slide| slide.from);
            let start = left.saturating_sub(MARGIN).min(from.floor() as usize);
            let end = (left + MARGIN).max(from.ceil() as usize) + 1;
            return (start, end.min(self.dims.len() - 1));
        }
        self.page_tops.window(
            f32::from(-self.scroll.offset().y),
            f32::from(self.scroll.bounds().size.height),
        )
    }

    /// Keep only the pages near the viewport rasterized: render missing / stale
    /// visible pages (at a DPI-, zoom-, and quality-aware scale) and evict the rest.
    /// Called every frame from `render` — cheap (a window calc + slot scan); it only
    /// spawns/evicts when something actually changed. This is what bounds an open
    /// PDF's memory to the on-screen pages instead of the whole document.
    fn ensure_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Free atlas textures retired by an earlier re-render (we have a Window here).
        for arc in std::mem::take(&mut self.pending_drops) {
            cx.drop_image(arc, Some(window));
        }
        if self.dims.is_empty() || self.pdf.is_none() {
            return; // not loaded yet (still reading/parsing)
        }

        let page_width = self.page_width();
        let scale_factor = window.scale_factor();
        let (start, end) = self.raster_window();
        let generation = self.generation;

        // Keep a small recent working set. A fast fling can queue at most two
        // speculative text jobs; explicit selection and find jumps take priority.
        let focus = self.current_page_index();
        for page in (focus..=end).chain((start..focus).rev()) {
            self.text_lru.retain(|&p| p != page);
            self.text_lru.push_front(page);
            if self.page_text.values().filter(|s| matches!(s, TextSlot::Loading)).count() < 2 {
                self.ensure_page_text(page, cx);
            }
            self.ensure_match_rects(page);
        }
        self.text_lru.truncate(8.max(end - start + 1));
        self.page_text.retain(|&page, slot| {
            matches!(slot, TextSlot::Loading) || self.text_lru.contains(&page)
                || self.text_sel.is_some_and(|s| s.page == page)
                || self.sel_drag.is_some_and(|s| s.page == page)
        });
        self.matches.rects.retain(|page, _| self.text_lru.contains(page));

        // Decide what to (re-)render and what to evict. A visible page renders if it
        // has no bitmap or a stale-generation one; it keeps showing the old bitmap
        // meanwhile. An off-window page drops its bitmap.
        let focus_page = self.current_page_index();
        for i in self.resident_pages.clone() {
            if !(start..=end).contains(&i) && let Some(arc) = self.pages[i].image.take() {
                cx.drop_image(arc, Some(window));
            }
        }
        self.resident_pages = start..end + 1;
        let document = self.document_generation;
        for worker in 0..2 {
            if self.workers.get(worker).is_some_and(|w| w.page.is_some()) {
                continue;
            }
            let Some(i) = (start..=end).filter(|&i| {
                let slot = &self.pages[i];
                slot.failed_gen != Some(generation)
                    && (slot.image.is_none() || slot.image_gen != generation)
                    && !self.workers.iter().any(|w| w.page == Some(i))
            }).min_by_key(|&i| i.abs_diff(focus_page)) else {
                break;
            };
            if worker == self.workers.len() {
                self.workers.push(raster::Worker::new(self.pdf.clone().expect("loaded PDF")));
            }
            let scale = render_scale(page_width, scale_factor, 1.0, self.dims[i].0);
            let job = self.workers[worker].render(i, scale);
            cx.spawn(async move |this, cx| {
                let page = job.await;
                let _ = this.update(cx, |this, cx| {
                    if this.document_generation != document {
                        return;
                    }
                    this.workers[worker].page = None;
                    cx.notify();
                    if this.generation != generation {
                        return;
                    }
                    let (s, e) = this.raster_window();
                    let slot = &mut this.pages[i];
                    match page {
                        Ok(img) if (s..=e).contains(&i) => {
                            if let Some(old) = slot.image.replace(img) {
                                this.pending_drops.push(old);
                            }
                            slot.image_gen = generation;
                        }
                        Ok(_) => {}
                        Err(error) => {
                            log::error!("PDF page {i}: {error}");
                            slot.failed_gen = Some(generation);
                        }
                    }
                });
            }).detach();
        }
    }

    /// Compact Lucide icon button matching Folio's toolbar controls.
    fn icon_control(
        &self,
        id: &'static str,
        icon: IconName,
        active: bool,
    ) -> gpui::Stateful<gpui::Div> {
        let style = (self.style)();
        let accent_tint = style.accent_tint();
        div()
            .id(id)
            .size(px(26.0))
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .when(active, move |s| {
                s.bg(accent_tint)
                    .text_color(style.accent)
                    .hover(move |h| h.bg(accent_tint))
                    .active(move |a| a.bg(style.pressed))
            })
            .when(!active, move |s| {
                s.text_color(style.header_muted)
                    .hover(move |h| h.bg(style.hover).text_color(style.header_fg))
                    .active(move |a| a.bg(style.pressed).text_color(style.header_fg))
            })
            .child(Icon::new(icon).size(px(14.0)))
    }

    /// Normalize shortcut symbols in tooltip labels for the current platform.
    fn tip_text(&self, text: impl Into<SharedString>) -> SharedString {
        platform_keys(&text.into()).into()
    }
}

impl EventEmitter<PdfEvent> for PdfView {}

fn platform_keys(s: &str) -> String {
    if cfg!(target_os = "macos") {
        return s.to_string();
    }
    let mut out = String::new();
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    for c in s.chars() {
        match c {
            '⌘' | '⌃' => ctrl = true,
            '⌥' => alt = true,
            '⇧' => shift = true,
            _ => {
                for (on, name) in [(ctrl, "Ctrl+"), (alt, "Alt+"), (shift, "Shift+")] {
                    if on {
                        out.push_str(name);
                    }
                }
                (ctrl, alt, shift) = (false, false, false);
                out.push(c);
            }
        }
    }
    out
}

/// Translate a scroll event over the page-nav hotzone into a single page step:
/// `+1` for next page (wheel down), `-1` for previous page (wheel up), `0` if
/// smooth-scroll travel hasn't reached one step yet.
fn wheel_page_step(delta: gpui::ScrollDelta, accum: &mut f32) -> i32 {
    const PIXEL_STEP: f32 = 36.0;
    match delta {
        gpui::ScrollDelta::Lines(lines) => {
            *accum = 0.0;
            if lines.y < 0.0 {
                1
            } else if lines.y > 0.0 {
                -1
            } else {
                0
            }
        }
        gpui::ScrollDelta::Pixels(pixels) => {
            let dy = f32::from(pixels.y);
            if dy == 0.0 {
                return 0;
            }
            if *accum != 0.0 && accum.signum() != dy.signum() {
                *accum = 0.0;
            }
            *accum += dy;
            if *accum <= -PIXEL_STEP {
                *accum = 0.0;
                1
            } else if *accum >= PIXEL_STEP {
                *accum = 0.0;
                -1
            } else {
                0
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn is_pdf_sees_through_url_queries() {
        assert!(super::is_pdf("report.pdf"));
        assert!(super::is_pdf("Report.PDF "));
        assert!(super::is_pdf("https://x.test/report.pdf?v=2"));
        assert!(!super::is_pdf("report.pdf.png"));
        assert!(!super::is_pdf("a.png?name=report.pdf"));
    }

    use super::*;

    #[test]
    fn detects_pdf_extension() {
        assert!(is_pdf("a.pdf"));
        assert!(is_pdf("images/B.PDF"));
        assert!(!is_pdf("a.png"));
        assert!(!is_pdf("notapdf"));
    }

    // 10 US-Letter-ish pages (portrait): disp_h = 820 * 11/8.5 ≈ 1061.2 px each.
    fn letter_pages(n: usize) -> Vec<(f32, f32)> {
        vec![(8.5, 11.0); n]
    }

    #[test]
    fn window_at_top_covers_first_pages_plus_margin() {
        let dims = letter_pages(10);
        // Top of the document, ~900px viewport → page 0 visible, ±MARGIN(1).
        assert_eq!(keep_window(&dims, PAGE_WIDTH, 0.0, 900.0), (0, 1));
    }

    #[test]
    fn window_follows_scroll() {
        let dims = letter_pages(10);
        // Scrolled into page 2 (page tops ≈ 16, 1087, 2158, …).
        assert_eq!(keep_window(&dims, PAGE_WIDTH, 2200.0, 900.0), (1, 3));
    }

    #[test]
    fn window_clamps_at_the_end() {
        let dims = letter_pages(10);
        // Scrolled near the bottom: last pages, end clamped to the final index.
        let (start, end) = keep_window(&dims, PAGE_WIDTH, 9000.0, 900.0);
        assert_eq!(end, 9);
        assert!(start >= 5);
    }

    #[test]
    fn empty_doc_is_safe() {
        assert_eq!(keep_window(&[], PAGE_WIDTH, 0.0, 900.0), (0, 0));
    }

    #[test]
    fn current_page_tracks_scroll() {
        let dims = letter_pages(10);
        assert_eq!(PageTops::new(&dims, PAGE_WIDTH).current(0.0), 0);
        // Page tops ≈ 16, 1087, 2158; scrolled to 2200 sits in page 2.
        assert_eq!(PageTops::new(&dims, PAGE_WIDTH).current(2200.0), 2);
    }

    #[test]
    fn page_top_y_accumulates() {
        let dims = letter_pages(10);
        assert_eq!(PageTops::new(&dims, PAGE_WIDTH).0[0], PAGE_PAD_Y);
        // page 1 top = pad + one page height + gap.
        let expected = PAGE_PAD_Y + display_height((8.5, 11.0), PAGE_WIDTH) + PAGE_GAP;
        assert!((PageTops::new(&dims, PAGE_WIDTH).0[1] - expected).abs() < 0.01);
    }

    #[test]
    fn zoom_widens_layout() {
        let dims = letter_pages(3);
        // A wider column pushes later pages further down.
        let one = PageTops::new(&dims, PAGE_WIDTH).0[2];
        let two = PageTops::new(&dims, PAGE_WIDTH * 2.0).0[2];
        assert!(two > one);
    }

    #[test]
    fn render_scale_scales_with_dpi_quality_and_clamps() {
        // US-Letter (612pt) at base width, native (1×): ~1.34.
        let s = render_scale(PAGE_WIDTH, 1.0, 1.0, 612.0);
        assert!((s - 1.339).abs() < 0.01);
        // 2× display ratio doubles it.
        assert!((render_scale(PAGE_WIDTH, 2.0, 1.0, 612.0) - 2.0 * s).abs() < 0.01);
        // Quality multiplies too.
        assert!((render_scale(PAGE_WIDTH, 1.0, 2.0, 612.0) - 2.0 * s).abs() < 0.01);
        // Clamped at the top end.
        assert_eq!(render_scale(PAGE_WIDTH, 4.0, 3.0, 100.0), MAX_RENDER_SCALE);
        // Zero-width page falls back, never divides by zero.
        assert_eq!(render_scale(PAGE_WIDTH, 2.0, 1.0, 0.0), 1.5);
    }

    #[test]
    fn outline_tree_nests_levels_and_tracks_descendants() {
        let items = vec![
            OutlineItem { title: "1".into(), level: 0, page: Some(0) },
            OutlineItem { title: "1.1".into(), level: 1, page: Some(1) },
            OutlineItem { title: "1.1.1".into(), level: 2, page: Some(2) },
            OutlineItem { title: "2".into(), level: 0, page: Some(5) },
        ];
        let tree = build_outline_tree(&items);
        assert_eq!(tree.len(), 2);
        assert_eq!(tree[0].children.len(), 1);
        assert_eq!(tree[0].children[0].children.len(), 1);
        assert!(tree[0].contains_index(2));
        assert!(!tree[1].contains_index(2));
    }

    #[test]
    fn wheel_page_step_handles_discrete_wheel_and_smooth_trackpad() {
        let mut accum = 0.0;
        // Discrete mouse wheel: one notch = one page regardless of line count.
        assert_eq!(wheel_page_step(gpui::ScrollDelta::Lines(point(0.0, -3.0)), &mut accum), 1);
        assert_eq!(wheel_page_step(gpui::ScrollDelta::Lines(point(0.0, 3.0)), &mut accum), -1);
        assert_eq!(wheel_page_step(gpui::ScrollDelta::Lines(point(1.0, 0.0)), &mut accum), 0);
        // Smooth trackpad: accumulates until threshold, flips once, resets on reversal.
        assert_eq!(wheel_page_step(gpui::ScrollDelta::Pixels(point(px(0.0), px(-20.0))), &mut accum), 0);
        assert_eq!(wheel_page_step(gpui::ScrollDelta::Pixels(point(px(0.0), px(-20.0))), &mut accum), 1);
        assert_eq!(accum, 0.0);
        assert_eq!(wheel_page_step(gpui::ScrollDelta::Pixels(point(px(0.0), px(-25.0))), &mut accum), 0);
        assert_eq!(wheel_page_step(gpui::ScrollDelta::Pixels(point(px(0.0), px(20.0))), &mut accum), 0);
        assert_eq!(wheel_page_step(gpui::ScrollDelta::Pixels(point(px(0.0), px(20.0))), &mut accum), -1);
    }

    #[test]
    fn resolve_spread_applies_default_on_initial_load_and_preserves_on_reload() {
        assert_eq!(resolve_spread(None, true, true, 5), Some(0));
        assert_eq!(resolve_spread(None, true, true, 1), None);
        assert_eq!(resolve_spread(None, false, true, 5), None);
        // Reload keeps the user's current mode rather than re-applying the default.
        assert_eq!(resolve_spread(None, true, false, 5), None);
        assert_eq!(resolve_spread(Some(3), false, false, 4), Some(2));
        assert_eq!(resolve_spread(Some(2), true, false, 1), None);
    }
}

fn resolve_spread(
    current: Option<usize>,
    default_two_page: bool,
    initial_load: bool,
    page_count: usize,
) -> Option<usize> {
    if page_count < 2 {
        return None;
    }
    if initial_load {
        default_two_page.then_some(0)
    } else {
        current.map(|i| i.min(page_count - 2))
    }
}
