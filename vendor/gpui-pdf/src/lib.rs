//! **PDF viewing for [GPUI](https://www.gpui.rs/)** — a page-virtualized viewer
//! built on the pure-Rust [`hayro`](https://crates.io/crates/hayro) rasterizer (no
//! native libraries, no system-font dependency).
//!
//! Two layers, use whichever fits:
//!
//! - **Low-level primitives** (host-agnostic, pure): [`parse`] a PDF once, read page
//!   sizes with [`page_dims`], rasterize a page to a [`gpui::RenderImage`] with
//!   [`render_page`], and compute the on-screen page range with [`keep_window`].
//!   Build your own viewer on these.
//! - **A ready component**: [`PdfView`] — a self-contained gpui entity that owns its
//!   document, scroll position, off-thread rendering, and viewport eviction, so an
//!   800-page file stays as light as a one-pager. It also has built-in **zoom**,
//!   **page navigation** (including a jump-to-page input), and **DPI-aware**
//!   rendering with a host-settable **quality** multiplier. Construct it inside
//!   `cx.new` and render the `Entity<PdfView>` like any child view.
//!
//! ```no_run
//! # use std::rc::Rc;
//! # use std::path::PathBuf;
//! # use gpui::AppContext;
//! # use gpui_pdf::{PdfView, PdfStyle};
//! # fn demo(cx: &mut gpui::App, path: PathBuf) {
//! let view = cx.new(|cx| {
//!     PdfView::new(path, Rc::new(PdfStyle::default), Rc::new(|| 1.0), window, cx)
//! });
//! // then `view.clone()` into your element tree; call `view.update(cx, |v, cx|
//! // v.release(window, cx))` before dropping it (e.g. when its tab closes).
//! # let _ = view;
//! # }
//! ```

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use gpui::{
    Animation, AnimationExt as _, AnyView, App, AppContext, Bounds, BoxShadow, Context, Entity,
    EventEmitter, FocusHandle, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, ParentElement, Render, RenderImage, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, hsla, img, point,
    prelude::FluentBuilder, px, size,
};
use gpui_kit::{assets::IconName, component::Icon};
use folio_ui::SharedSelectionIndicator;
#[cfg(feature = "search")]
use gpui_kit::component::{
    Sizable,
    input::{Input, InputEvent, InputState},
};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use image::{Frame, RgbaImage};

#[cfg(feature = "markup")]
use gpui::{ClickEvent, MouseMoveEvent, PathBuilder, canvas, deferred};

#[cfg(feature = "markup")]
mod layout;
#[cfg(feature = "markup")]
mod silhouette;
#[cfg(feature = "markup")]
mod text;
#[cfg(feature = "markup")]
pub use silhouette::{RoundedCorner, SilhouetteContour, build_highlight_silhouette};
#[cfg(feature = "markup")]
pub use text::{DragCaret, NormPoint, NormRect, PageText, Selection, extract_page_text};

/// PDF outline / table-of-contents + link extraction (always available — no deps).
mod outline;
pub use outline::{LinkTarget, OutlineItem, PdfLink, outline, page_links};

#[cfg(feature = "forms")]
mod forms;
#[cfg(feature = "forms")]
pub use forms::{FieldKind, FormField, form_fields, normalize_form_appearances, set_form_value};

// ─────────────────────────────── Low-level primitives ───────────────────────────────

/// A parsed PDF. Parse once (not per page) — re-parsing a large file for every page
/// is slow and churns the allocator. [`hayro`]'s `Pdf` is `Send + Sync` (std
/// feature) and caches pages internally, so it's shared via `Arc` across the
/// background render tasks.
pub type Document = Pdf;

/// Why loading a PDF failed.
#[derive(Debug)]
pub enum LoadError {
    /// The PDF is encrypted and the supplied password was missing or wrong — the
    /// caller can prompt for a password and retry via [`parse_with_password`].
    Locked,
    /// Any other failure (malformed file, unsupported encryption, …).
    Other(String),
}

/// Parse a PDF's bytes into a reusable [`Document`]. The `Document` owns the bytes,
/// so the caller can drop its own copy. Returns [`LoadError::Locked`] for a
/// password-protected file (retry with [`parse_with_password`]).
pub fn parse(bytes: Arc<Vec<u8>>) -> Result<Arc<Document>, LoadError> {
    parse_with_password(bytes, "")
}

/// Like [`parse`], but supplies a decryption `password` for an encrypted PDF.
/// Returns [`LoadError::Locked`] if the file is password-protected and `password`
/// is missing or incorrect.
pub fn parse_with_password(
    bytes: Arc<Vec<u8>>,
    password: &str,
) -> Result<Arc<Document>, LoadError> {
    // Form display correctness: give every form widget a directly-renderable
    // appearance stream before hayro sees the bytes (see `forms`). A no-op
    // (or an encrypted/unparseable file) keeps the original bytes.
    #[cfg(feature = "forms")]
    let bytes = normalize_form_appearances(&bytes)
        .map(Arc::new)
        .unwrap_or(bytes);
    match Pdf::new_with_password(bytes, password) {
        Ok(pdf) => Ok(Arc::new(pdf)),
        Err(LoadPdfError::Decryption(DecryptionError::PasswordProtected)) => Err(LoadError::Locked),
        Err(e) => Err(LoadError::Other(format!("parse PDF: {e:?}"))),
    }
}

/// Everything [`PdfView`] needs to display a document: the parsed doc, per-page
/// sizes, the outline, per-page links — and, under `forms`, the form fields.
struct Prepared {
    doc: Arc<Document>,
    dims: Vec<(f32, f32)>,
    toc: Vec<OutlineItem>,
    links: Vec<Vec<PdfLink>>,
    /// Enumerated from the ORIGINAL bytes (not the display-normalized ones), so
    /// values/rects match what [`set_form_value`] will rewrite on disk.
    #[cfg(feature = "forms")]
    fields: Vec<FormField>,
}

/// Parse `bytes` with `password` and measure it — the off-thread half of a load,
/// shared by the initial open, a password [`PdfView::unlock`], and
/// [`PdfView::replace_bytes`].
fn prepare(bytes: Arc<Vec<u8>>, password: &str) -> Result<Prepared, LoadError> {
    #[cfg(feature = "forms")]
    let fields = form_fields(&bytes);
    let doc = parse_with_password(bytes, password)?;
    let dims = page_dims(&doc);
    let toc = crate::outline::outline(&doc);
    let links = crate::outline::page_links(&doc);
    Ok(Prepared {
        doc,
        dims,
        toc,
        links,
        #[cfg(feature = "forms")]
        fields,
    })
}

/// Each page's `(width, height)` in points — cheap to read (no rasterization), so a
/// viewer can lay out correctly-sized page slots before any page renders.
pub fn page_dims(doc: &Document) -> Vec<(f32, f32)> {
    doc.pages().iter().map(|p| p.render_dimensions()).collect()
}

fn rasterize_page_bgra(doc: &Document, idx: usize, scale: f32) -> Result<(u32, u32, Vec<u8>), String> {
    let pixmaps = hayro::render_pdf(doc, scale, InterpreterSettings::default(), Some(idx..=idx))
        .ok_or_else(|| format!("render page {idx}"))?;
    let pixmap = pixmaps
        .into_iter()
        .next()
        .ok_or_else(|| format!("no page {idx}"))?;

    let (w, h) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
    let src = pixmap.data_as_u8_slice(); // premultiplied RGBA8, row-major
    let mut bgra = vec![0u8; src.len()];
    for (out, p) in bgra
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src.as_chunks::<4>().0)
    {
        // Composite premultiplied src over white (out = src + 255-a; src ≤ a so no
        // overflow), then RGBA→BGRA (gpui's RenderImage is BGRA).
        let add = 255 - p[3];
        out[0] = p[2].saturating_add(add); // B
        out[1] = p[1].saturating_add(add); // G
        out[2] = p[0].saturating_add(add); // R
        out[3] = 255;
    }
    Ok((w, h, bgra))
}

/// Rasterize a single page (0-based) of an already-parsed [`Document`] at `scale`
/// (PDF point-size × this) to a BGRA `RenderImage` composited onto white. Higher
/// scale = sharper but more memory; [`PdfView`] picks `scale` from the display's
/// pixel ratio, zoom, and quality so pages are crisp without wasting memory.
pub fn render_page(doc: &Document, idx: usize, scale: f32) -> Result<Arc<RenderImage>, String> {
    let (w, h, bgra) = rasterize_page_bgra(doc, idx, scale)?;
    let buf = RgbaImage::from_raw(w, h, bgra).ok_or_else(|| "bad pixel buffer".to_string())?;
    Ok(Arc::new(RenderImage::new(vec![Frame::new(buf)])))
}

fn render_page_rehydratable(
    doc: &Arc<Document>,
    idx: usize,
    scale: f32,
) -> Result<Arc<RenderImage>, String> {
    render_page(doc, idx, scale)
}

/// True if a link/image `src` points at a PDF (by extension, case-insensitive).
pub fn is_pdf(src: &str) -> bool {
    let src = src.trim_end();
    // A URL query (`report.pdf?v=2`) doesn't change what the file is; `#`
    // stays — it's the page-jump anchor (`file.pdf#p3`), stripped by callers.
    let path = src.split('?').next().unwrap_or(src);
    path.to_lowercase().ends_with(".pdf")
}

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

/// The inclusive page-index range `(start, end)` to keep rasterized for the given
/// scroll position: the pages intersecting the viewport, padded by [`MARGIN`]. Pure
/// (mirrors [`PdfView`]'s slot layout) so it's unit-testable. `page_width` is the
/// on-screen column width (base × zoom); `scroll_y` is how far the content is
/// scrolled down (px ≥ 0); `viewport_h` is the visible height (px).
pub fn keep_window(
    dims: &[(f32, f32)],
    page_width: f32,
    scroll_y: f32,
    viewport_h: f32,
) -> (usize, usize) {
    if dims.is_empty() {
        return (0, 0);
    }
    // Before the first paint the viewport height is unknown (0); assume a page or so
    // high so the first pages still render.
    let vh = if viewport_h > 1.0 { viewport_h } else { 900.0 };
    let top = scroll_y.max(0.0);
    let bottom = top + vh;

    let mut y = PAGE_PAD_Y;
    let mut first: Option<usize> = None;
    let mut last = 0usize;
    for (i, dim) in dims.iter().enumerate() {
        let page_top = y;
        let page_bottom = y + display_height(*dim, page_width);
        if page_bottom > top && page_top < bottom {
            first.get_or_insert(i);
            last = i;
        }
        y = page_bottom + PAGE_GAP;
    }
    let first = first.unwrap_or(0);
    let start = first.saturating_sub(MARGIN);
    let end = (last + MARGIN).min(dims.len() - 1);
    (start, end)
}

/// The index of the topmost page intersecting the viewport top — the "current" page
/// for a page counter. Pure; mirrors the slot layout.
fn current_page(dims: &[(f32, f32)], page_width: f32, scroll_y: f32) -> usize {
    let top = scroll_y.max(0.0);
    let mut y = PAGE_PAD_Y;
    for (i, dim) in dims.iter().enumerate() {
        let page_bottom = y + display_height(*dim, page_width);
        if page_bottom > top {
            return i;
        }
        y = page_bottom + PAGE_GAP;
    }
    dims.len().saturating_sub(1)
}

/// The y offset (px) of page `index`'s top in the laid-out column. Pure.
fn page_top_y(dims: &[(f32, f32)], page_width: f32, index: usize) -> f32 {
    let mut y = PAGE_PAD_Y;
    for dim in dims.iter().take(index) {
        y += display_height(*dim, page_width) + PAGE_GAP;
    }
    y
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
}

impl OutlineMode {
    fn from_stored(raw: u8) -> Self {
        match raw {
            1 => Self::Bookmarks,
            2 => Self::Directory,
            _ => Self::Thumbnails,
        }
    }

    fn to_stored(self) -> u8 {
        match self {
            Self::Thumbnails => 0,
            Self::Bookmarks => 1,
            Self::Directory => 2,
        }
    }
}

/// Callback invoked when the user toggles a bookmark on a 0-based page index.
pub type ToggleBookmarkFn = Rc<dyn Fn(usize, bool, &mut Window, &mut App)>;

#[derive(Clone, Debug)]
struct PdfOutlineNode {
    index: usize,
    level: usize,
    title: SharedString,
    page: Option<usize>,
    children: Vec<PdfOutlineNode>,
}

impl PdfOutlineNode {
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
/// Smallest / largest render-quality multiplier the viewer honors.
const MIN_QUALITY: f32 = 0.25;
const MAX_QUALITY: f32 = 3.0;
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

/// Colors for the [`PdfView`] chrome. Map your theme onto this; [`PdfStyle::default`]
/// is a neutral dark palette.
#[derive(Clone, Copy)]
pub struct PdfStyle {
    /// Chrome background (view rail and side drawers).
    pub bg: Hsla,
    /// Reading-stage pasteboard background behind PDF pages.
    pub canvas_bg: Hsla,
    /// Page and control outlines.
    pub border: Hsla,
    /// Panel separators, toolbar rules and outline guides.
    pub divider: Hsla,
    /// Background of an unrendered page slot (placeholder).
    pub placeholder_bg: Hsla,
    /// "Page N" / "Loading…" placeholder text.
    pub placeholder_fg: Hsla,
    /// Header filename and control text.
    pub header_fg: Hsla,
    /// Header "· N pages" / page counter text.
    pub header_muted: Hsla,
    /// Elevated paper surface for floating bars, popovers and tooltips.
    pub surface: Hsla,
    /// Crisp border for floating cards and popovers.
    pub card_border: Hsla,
    /// Neutral hover surface for controls.
    pub hover: Hsla,
    /// Neutral pressed surface for controls.
    pub pressed: Hsla,
    /// Brand accent color for active toggles and focus rings.
    pub accent: Hsla,
    /// Whether the active palette is dark.
    pub is_dark: bool,
}

impl Default for PdfStyle {
    fn default() -> Self {
        Self {
            bg: hsla(0.0, 0.0, 0.12, 1.0),
            canvas_bg: hsla(0.0, 0.0, 0.09, 1.0),
            border: hsla(0.0, 0.0, 1.0, 0.10),
            divider: hsla(0.0, 0.0, 1.0, 0.10),
            placeholder_bg: hsla(0.0, 0.0, 1.0, 0.04),
            placeholder_fg: hsla(0.0, 0.0, 1.0, 0.40),
            header_fg: hsla(0.0, 0.0, 1.0, 0.70),
            header_muted: hsla(0.0, 0.0, 1.0, 0.40),
            surface: hsla(0.0, 0.0, 0.16, 1.0),
            card_border: hsla(0.0, 0.0, 1.0, 0.14),
            hover: hsla(0.0, 0.0, 1.0, 0.08),
            pressed: hsla(0.0, 0.0, 1.0, 0.14),
            accent: hsla(0.61, 0.90, 0.62, 1.0),
            is_dark: true,
        }
    }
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

/// Supplies the current [`PdfStyle`] at paint time. Because [`PdfView`] is a
/// persistent entity (not rebuilt by its parent each frame), it reads its colors
/// through this closure — returning fresh colors each call lets the viewer follow
/// live theme changes (and differ per window) without the host pushing updates.
pub type PdfStyleFn = Rc<dyn Fn() -> PdfStyle>;

/// Supplies the current render-quality multiplier at paint time (1.0 = native DPI;
/// < 1 is faster and softer, > 1 supersamples). Read like [`PdfStyleFn`], so a host
/// setting change (e.g. a Settings slider) re-renders all open viewers — in every
/// window — automatically. Clamped to a sane range internally.
pub type PdfQualityFn = Rc<dyn Fn() -> f32>;

/// A highlight to draw on the PDF, located by its quote. The host derives these from
/// its own store (e.g. the markdown blocks that link this PDF) and hands them to the
/// viewer via [`PdfView::set_highlights`]; the viewer finds the quote with the text
/// layer and draws a translucent box over each line it spans. (`markup` feature.)
#[cfg(feature = "markup")]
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

/// Invoked with the highlight ID and whether the click completes a double-click.
#[cfg(feature = "markup")]
pub type HighlightClickFn = Rc<dyn Fn(u64, bool, &mut Window, &mut gpui::App)>;

/// Invoked with the highlight ID when its bottom-right canvas badge is clicked.
#[cfg(feature = "markup")]
pub type CanvasBadgeClickFn = Rc<dyn Fn(u64, &mut Window, &mut gpui::App)>;

/// Invoked when the user finishes a drag-selection in "highlight mode": the page
/// (0-based), the selected one-line quote, which occurrence of it on the page, and the
/// label of the picked color (the opaque tag from [`set_highlight_palette`], for the
/// host to store). The host turns this into a stored note. (`markup` feature.)
#[cfg(feature = "markup")]
pub type CreateHighlightFn =
    Rc<dyn Fn(usize, String, usize, SharedString, &mut Window, &mut gpui::App)>;

/// Invoked when a highlight or annotation is created (from text selection, box-content
/// selection, or the Chrome-style floating selection pill): `(page, quote, occurrence,
/// rects, region, color_name, open_comment, window, cx)`.
#[cfg(feature = "markup")]
pub type CreateAnnotationFn = Rc<
    dyn Fn(
        usize,
        String,
        usize,
        Vec<NormRect>,
        Option<NormRect>,
        SharedString,
        bool,
        &mut Window,
        &mut gpui::App,
    ),
>;

/// Invoked when the user finishes a box-drag in "area mode": the page (0-based), the
/// dragged rect in normalized page coordinates, and the label of the picked color.
/// The host stores it and hands it back as a [`Highlight`] with `region` set.
/// (`markup` feature.)
#[cfg(feature = "markup")]
pub type CreateAreaFn = Rc<dyn Fn(usize, NormRect, SharedString, &mut Window, &mut gpui::App)>;

/// Invoked when the user clicks the translate action on the selection pill. (`markup` feature.)
#[cfg(feature = "markup")]
pub type TranslateSelectionFn = Rc<dyn Fn(String, &mut Window, &mut gpui::App)>;

/// Invoked when the user clears highlights over the current selection:
/// `(page, erase_rects, box_rect, window, cx)`. (`markup` feature.)
#[cfg(feature = "markup")]
pub type ClearHighlightFn =
    Rc<dyn Fn(usize, Vec<NormRect>, Option<NormRect>, &mut Window, &mut gpui::App)>;

/// Invoked when the user sends the current selection to a canvas:
/// `(page, quote, occurrence, rects, region, window, cx)`. (`markup` feature.)
#[cfg(feature = "markup")]
pub type SendToCanvasFn =
    Rc<dyn Fn(usize, String, usize, Vec<NormRect>, Option<NormRect>, &mut Window, &mut gpui::App)>;

#[cfg(feature = "markup")]
fn rects_overlap(a: NormRect, b: NormRect) -> bool {
    let ox = a.right().min(b.right()) - a.x.max(b.x);
    let oy = a.bottom().min(b.bottom()) - a.y.max(b.y);
    ox > 0.0005 && oy > 0.0005
}

/// The normalized rect spanned by two drag endpoints, in either direction.
/// (`markup` feature.)
#[cfg(feature = "markup")]
fn norm_rect_between(a: NormPoint, b: NormPoint) -> NormRect {
    NormRect {
        x: a.x.min(b.x),
        y: a.y.min(b.y),
        w: (a.x - b.x).abs(),
        h: (a.y - b.y).abs(),
    }
}

/// In-progress pointer drag selection state (with column & line stickiness).
#[cfg(feature = "markup")]
#[derive(Clone, Copy, Debug)]
struct DragSelection {
    page: usize,
    start_pt: NormPoint,
    current_pt: NormPoint,
    start_screen: gpui::Point<gpui::Pixels>,
    current_screen: gpui::Point<gpui::Pixels>,
    anchor_run: Option<usize>,
    focus_run: Option<usize>,
    preferred_block: Option<usize>,
    previous_line: Option<usize>,
}

/// A completed text or box selection, ready for copy or markup actions.
#[cfg(feature = "markup")]
#[derive(Clone, Copy, Debug)]
struct TextSelection {
    page: usize,
    start_pt: NormPoint,
    end_pt: NormPoint,
    is_box: bool,
    run_range: Option<(usize, usize)>,
}

/// Paint closed rounded silhouette contours onto a GPUI `Window` via `PathBuilder`.
#[cfg(feature = "markup")]
fn paint_silhouette_contours(
    origin: gpui::Point<gpui::Pixels>,
    contours: &[SilhouetteContour],
    fill: Hsla,
    stroke: Option<Hsla>,
    window: &mut Window,
) {
    if contours.is_empty() {
        return;
    }
    let to_pt = |p: (f32, f32)| point(origin.x + px(p.0), origin.y + px(p.1));
    let append_contours = |builder: &mut PathBuilder| {
        for contour in contours {
            let Some(first) = contour.corners.first() else {
                continue;
            };
            builder.move_to(to_pt(first.before));
            for c in &contour.corners {
                let p0 = c.before;
                let ctrl = c.vertex;
                let p2 = c.after;
                builder.line_to(to_pt(p0));
                // Exact quadratic Bezier (p0, ctrl, p2) -> cubic Bezier (p0, c1, c2, p2).
                let c1 = (
                    p0.0 + (ctrl.0 - p0.0) * (2.0 / 3.0),
                    p0.1 + (ctrl.1 - p0.1) * (2.0 / 3.0),
                );
                let c2 = (
                    p2.0 + (ctrl.0 - p2.0) * (2.0 / 3.0),
                    p2.1 + (ctrl.1 - p2.1) * (2.0 / 3.0),
                );
                builder.cubic_bezier_to(to_pt(p2), to_pt(c1), to_pt(c2));
            }
            builder.close();
        }
    };
    if fill.a > 0.0 {
        let mut fill_builder = PathBuilder::fill();
        append_contours(&mut fill_builder);
        if let Ok(path) = fill_builder.build() {
            window.paint_path(path, fill);
        }
    }
    if let Some(stroke_color) = stroke
        && stroke_color.a > 0.0
    {
        let mut stroke_builder = PathBuilder::stroke(px(1.25));
        append_contours(&mut stroke_builder);
        if let Ok(path) = stroke_builder.build() {
            window.paint_path(path, stroke_color);
        }
    }
}

/// Invoked from the load-failure pane's "Open in system viewer" button, so the
/// host can hand the file to the OS default app — the viewer itself stays
/// host-agnostic (no process spawning). Set via [`PdfView::set_on_open_external`];
/// without it the pane shows no button.
pub type OpenExternalFn = Rc<dyn Fn(&mut Window, &mut gpui::App)>;

/// Cache state for a page's extracted text layer. (`markup` feature.)
#[cfg(feature = "markup")]
enum TextSlot {
    Loading,
    Ready(PageText),
    Failed,
}

/// One find-in-PDF match: the page it's on and one normalized rect per line it spans.
/// (`search` feature.)
#[cfg(feature = "search")]
struct SearchMatch {
    page: usize,
    rects: Vec<NormRect>,
}

/// A page-virtualized PDF viewer: a scrollable column of page slots, each sized from
/// the PDF's page dimensions up front (so the scrollbar is correct for the whole
/// document) but only rasterized while near the viewport. Pages scrolled away are
/// freed — CPU pixel buffer *and* GPU atlas texture — so memory is bounded by what's
/// on screen rather than the page count.
///
/// Built-in controls: a header with page navigation (‹ / ›, a click-to-edit page
/// counter you can type a number into) and zoom (−, a percentage that resets to
/// 100%, +); the keyboard shortcuts PageUp / PageDown / Home / End and ⌘=/⌘-/⌘0
/// (when the viewer is focused — click it first); DPI-aware rasterization scaled by
/// the host's [quality](PdfQualityFn) multiplier; and no blanking on zoom/quality
/// changes (the old bitmap is shown, rescaled, until the crisp one lands).
///
/// Emitted when the view's lock state changes — encrypted-and-locked, unlocked, or a
/// failed unlock — so a host rendering a password prompt around the viewer knows to
/// re-render. (Fired only on these transitions, not on every redraw.)
pub enum PdfEvent {
    LockChanged,
    /// The file couldn't be read or parsed (see [`PdfView::load_error`]) —
    /// terminal for this view; the viewer shows the message in place of the
    /// loading placeholder. Also fired when a retry-unlock fails with a
    /// non-password error (e.g. an unsupported encryption handler discovered
    /// at unlock time), so a password prompt knows to stand down.
    LoadFailed,
    /// A form-field widget was clicked (`forms` feature): the field's
    /// description and its current window-space bounds — everything a host
    /// needs to toggle a checkbox or seat a text input right over the widget,
    /// write through [`set_form_value`], persist, and call
    /// [`PdfView::replace_bytes`].
    #[cfg(feature = "forms")]
    FieldClicked {
        field: FormField,
        bounds: Bounds<Pixels>,
    },
}

/// Construct with [`PdfView::new`] inside `cx.new`; it loads and measures the file
/// off-thread. Render the resulting `Entity<PdfView>` like any child view. Call
/// [`release`](PdfView::release) before dropping it (e.g. when its tab closes) to
/// free the atlas textures gpui won't free on plain drop.
pub struct PdfView {
    #[allow(dead_code)]
    path: PathBuf,
    style: PdfStyleFn,
    quality: PdfQualityFn,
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
    /// Handler behind the failure pane's "Open in system viewer" button.
    on_open_external: Option<OpenExternalFn>,
    /// `(width, height)` in points per page — drives page-slot sizing.
    dims: Vec<(f32, f32)>,
    /// Per-page render state; only pages near the viewport hold a bitmap.
    pages: Vec<Slot>,
    /// One page job per view, including jobs for a previous viewport or document.
    page_rendering: bool,
    /// Low-resolution page previews are generated only for visible thumbnail rows.
    thumbnails: Vec<Option<Arc<RenderImage>>>,
    thumbnail_loading: Vec<bool>,
    thumbnail_scroll: ScrollHandle,
    thumbnail_scrollbar_drag: Option<f32>,
    /// Bookmarked 0-based page indices, persisted by the host.
    bookmarks: BTreeSet<usize>,
    on_toggle_bookmark: Option<ToggleBookmarkFn>,
    bookmark_scroll: ScrollHandle,
    bookmark_scrollbar_drag: Option<f32>,
    /// Shared-element sliding indicator state for the 3-tab sidebar header.
    outline_tab_selection: SharedSelectionIndicator<OutlineMode>,
    document_generation: u64,
    scroll: ScrollHandle,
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
    /// The quality multiplier the pages were last rendered at; compared against the
    /// `quality` source each frame to detect a host setting change.
    last_quality: f32,
    /// Bumped whenever the render scale changes (zoom or quality). Visible pages with
    /// an older `image_gen` re-render; in-flight renders from an older generation are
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
    /// Form-field widgets (`forms` feature), enumerated on load from the
    /// original bytes. Overlaid like `links`; a click emits
    /// [`PdfEvent::FieldClicked`].
    #[cfg(feature = "forms")]
    form_fields: Vec<FormField>,
    /// Highlights to draw (markup), provided by the host.
    #[cfg(feature = "markup")]
    highlights: Vec<Highlight>,
    /// Per-page extracted text layer, built lazily for pages with highlights.
    #[cfg(feature = "markup")]
    page_text: std::collections::HashMap<usize, TextSlot>,
    /// Click handler for a highlight (markup).
    #[cfg(feature = "markup")]
    on_highlight: Option<HighlightClickFn>,
    #[cfg(feature = "markup")]
    on_canvas_badge: Option<CanvasBadgeClickFn>,
    /// The next page drag selects a rectangular region.
    #[cfg(feature = "markup")]
    area_mode: bool,
    /// Called when an area drag finishes, so the host stores it (markup).
    #[cfg(feature = "markup")]
    on_create_area: Option<CreateAreaFn>,
    /// In-progress drag selection (with sticky column/line tracking).
    #[cfg(feature = "markup")]
    sel_drag: Option<DragSelection>,
    /// Whether the current drag (`sel_drag`) is a rectangular box selection (`⬚` or `Alt`+drag).
    #[cfg(feature = "markup")]
    box_drag: bool,
    /// A completed selection, available until dismissed or acted on.
    #[cfg(feature = "markup")]
    text_sel: Option<TextSelection>,
    /// Called when a drag-selection finishes, so the host stores the note (markup).
    #[cfg(feature = "markup")]
    on_create: Option<CreateHighlightFn>,
    /// Rich annotation creation callback (quote + rects + color + open_comment).
    #[cfg(feature = "markup")]
    on_create_annotation: Option<CreateAnnotationFn>,
    /// Host action for translating the selected text from the floating selection pill.
    #[cfg(feature = "markup")]
    on_translate: Option<TranslateSelectionFn>,
    #[cfg(feature = "markup")]
    on_ask_ai: Option<TranslateSelectionFn>,
    #[cfg(feature = "markup")]
    on_clear_highlight: Option<ClearHighlightFn>,
    #[cfg(feature = "markup")]
    on_send_to_canvas: Option<SendToCanvasFn>,
    /// Host-supplied highlight colors `(label, fill)`; the picker shows these and the
    /// label is echoed back on create. Empty → a single default yellow.
    #[cfg(feature = "markup")]
    palette: Vec<(SharedString, Hsla)>,
    /// Index into `palette` for new highlights.
    #[cfg(feature = "markup")]
    active_color: usize,
    /// Whether the color picker dropdown is showing.
    #[cfg(feature = "markup")]
    palette_open: bool,
    /// Page whose highlights are briefly flashing (after a jump from a note), if any.
    #[cfg(feature = "markup")]
    flash: Option<usize>,
    /// Bumped on each reveal; the deferred clear no-ops if a newer flash superseded it.
    #[cfg(feature = "markup")]
    flash_gen: u64,
    /// A reveal requested before the document finished loading; applied once it does.
    #[cfg(feature = "markup")]
    pending_reveal: Option<usize>,
    /// Whether the find-in-PDF bar is open. (`search` feature.)
    #[cfg(feature = "search")]
    search_open: bool,
    /// The current search query (edited in the find bar).
    #[cfg(feature = "search")]
    search_query: String,
    #[cfg(feature = "search")]
    search_input: Entity<InputState>,
    #[cfg(feature = "search")]
    _search_subscription: Subscription,
    /// Matches across the document, in reading order (page, then top-to-bottom).
    #[cfg(feature = "search")]
    matches: Vec<SearchMatch>,
    /// Index into `matches` of the focused match (the one ↑/↓/Enter cycle through).
    #[cfg(feature = "search")]
    current_match: Option<usize>,
}

impl PdfView {
    /// Create a viewer for `path`, kicking off the off-thread read + parse + measure.
    /// `style` supplies chrome colors and `quality` the DPI multiplier, both read at
    /// paint time (see [`PdfStyleFn`] / [`PdfQualityFn`]). Call inside
    /// `cx.new(|cx| PdfView::new(path, style, quality, window, cx))`.
    pub fn new(
        path: PathBuf,
        style: PdfStyleFn,
        quality: PdfQualityFn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        #[cfg(feature = "search")]
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("查找 PDF"));
        #[cfg(feature = "search")]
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
        let load_path = path.clone();
        cx.spawn(async move |this, cx| {
            // Read the file off-thread, keep the bytes (so an encrypted PDF can be
            // retried with a password without re-reading), then parse + measure.
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let bytes = Arc::new(std::fs::read(&load_path).map_err(|e| e.to_string())?);
                    Ok::<_, String>((bytes.clone(), prepare(bytes, "")))
                })
                .await;
            let (bytes, prepared) = match loaded {
                Ok(x) => x,
                Err(e) => {
                    log::error!("read pdf: {e}");
                    let _ = this.update(cx, |this, cx| {
                        this.fail_load(format!("Couldn’t read the file: {e}"), cx);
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
                        this.fail_load(format!("Couldn’t open the PDF: {e}"), cx);
                    }
                }
            });
        })
        .detach();

        let last_quality = quality().clamp(MIN_QUALITY, MAX_QUALITY);
        Self {
            path,
            style,
            quality,
            pdf: None,
            bytes: None,
            locked: false,
            unlock_failed: false,
            load_error: None,
            on_open_external: None,
            dims: Vec::new(),
            pages: Vec::new(),
            page_rendering: false,
            thumbnails: Vec::new(),
            thumbnail_loading: Vec::new(),
            thumbnail_scroll: ScrollHandle::new(),
            thumbnail_scrollbar_drag: None,
            bookmarks: BTreeSet::new(),
            on_toggle_bookmark: None,
            bookmark_scroll: ScrollHandle::new(),
            bookmark_scrollbar_drag: None,
            outline_tab_selection: SharedSelectionIndicator::default(),
            document_generation: 0,
            scroll: ScrollHandle::new(),
            scrollbar_drag: None,
            pan_drag: None,
            fit: Some(FitMode::Page),
            fit_viewport: (0.0, 0.0),
            zoom: 1.0,
            last_quality,
            generation: 0,
            pending_drops: Vec::new(),
            page_input: None,
            page_wheel_accum: 0.0,
            focus: cx.focus_handle(),
            outline: Vec::new(),
            outline_open: false,
            outline_mode: OutlineMode::from_stored(LAST_OUTLINE_MODE.load(Ordering::Relaxed)),
            collapsed_outline: std::collections::BTreeSet::new(),
            toc_scroll: ScrollHandle::new(),
            toc_scrollbar_drag: None,
            toc_width: 196.0,
            toc_drag: None,
            links: Vec::new(),
            #[cfg(feature = "forms")]
            form_fields: Vec::new(),
            #[cfg(feature = "markup")]
            highlights: Vec::new(),
            #[cfg(feature = "markup")]
            page_text: std::collections::HashMap::new(),
            #[cfg(feature = "markup")]
            on_highlight: None,
            #[cfg(feature = "markup")]
            on_canvas_badge: None,
            #[cfg(feature = "markup")]
            text_sel: None,
            #[cfg(feature = "markup")]
            area_mode: false,
            #[cfg(feature = "markup")]
            on_create_area: None,
            #[cfg(feature = "markup")]
            sel_drag: None,
            #[cfg(feature = "markup")]
            box_drag: false,
            #[cfg(feature = "markup")]
            on_create: None,
            #[cfg(feature = "markup")]
            on_create_annotation: None,
            #[cfg(feature = "markup")]
            on_translate: None,
            #[cfg(feature = "markup")]
            on_ask_ai: None,
            #[cfg(feature = "markup")]
            on_clear_highlight: None,
            #[cfg(feature = "markup")]
            on_send_to_canvas: None,
            #[cfg(feature = "markup")]
            palette: Vec::new(),
            #[cfg(feature = "markup")]
            active_color: 0,
            #[cfg(feature = "markup")]
            palette_open: false,
            #[cfg(feature = "markup")]
            flash: None,
            #[cfg(feature = "markup")]
            flash_gen: 0,
            #[cfg(feature = "markup")]
            pending_reveal: None,
            #[cfg(feature = "search")]
            search_open: false,
            #[cfg(feature = "search")]
            search_query: String::new(),
            #[cfg(feature = "search")]
            search_input,
            #[cfg(feature = "search")]
            _search_subscription: search_subscription,
            #[cfg(feature = "search")]
            matches: Vec::new(),
            #[cfg(feature = "search")]
            current_match: None,
        }
    }

    /// Store a freshly parsed document + its measurements and clear the lock — the
    /// shared tail of the initial load, a successful [`PdfView::unlock`], and
    /// [`PdfView::replace_bytes`].
    fn install_document(&mut self, prepared: Prepared, cx: &mut Context<Self>) {
        let n = prepared.dims.len();
        self.document_generation = self.document_generation.wrapping_add(1);
        self.generation = self.generation.wrapping_add(1);
        self.pdf = Some(prepared.doc);
        self.dims = prepared.dims;
        self.outline = prepared.toc;
        self.links = prepared.links;
        self.pending_drops
            .extend(std::mem::take(&mut self.thumbnails).into_iter().flatten());
        self.thumbnails = vec![None; n];
        self.thumbnail_loading = vec![false; n];
        #[cfg(feature = "forms")]
        {
            self.form_fields = prepared.fields;
        }
        // Page slots: on the initial load, empty ones (the next render's
        // `ensure_window` rasterizes the visible window). On a replace_bytes
        // reload, KEEP the old bitmaps and bump the generation instead — the
        // stale page paints until its crisp replacement lands, the same
        // no-blanking swap zoom and quality changes use (blanking every slot
        // flashed the whole viewer black on each form-field write).
        if self.pages.len() != n {
            for slot in std::mem::replace(&mut self.pages, vec![Slot::default(); n]) {
                if let Some(arc) = slot.image {
                    self.pending_drops.push(arc);
                }
            }
        }
        // Stale text layers would locate highlights against the old bytes.
        #[cfg(feature = "markup")]
        {
            self.page_text.clear();
            self.sel_drag = None;
            self.text_sel = None;
        }
        #[cfg(feature = "search")]
        if self.search_open && !self.search_query.trim().is_empty() {
            self.ensure_all_text(cx);
            self.recompute_matches(true, cx);
        }
        // Raw bytes are only needed to retry password decryption while locked.
        self.bytes = None;
        self.locked = false;
        self.unlock_failed = false;
        if self.fit.is_some() {
            self.fit_viewport = (0.0, 0.0);
            self.apply_fit(cx);
        }
        cx.emit(PdfEvent::LockChanged);
        cx.notify();
        // A note→PDF jump that arrived before the document loaded: apply it now.
        #[cfg(feature = "markup")]
        if let Some(p) = self.pending_reveal.take() {
            self.flash_to_page(p, cx);
        }
    }

    /// A field's window-space bounds right now, from its page-normalized rect
    /// — the inverse of `point_to_page`'s mapping (`bounds_for_item` is in the
    /// scroll element's unscrolled frame; y shifts by the scroll offset).
    /// `None` before the page has laid out. (`forms` feature.)
    #[cfg(feature = "forms")]
    fn field_screen_bounds(
        &self,
        page: usize,
        nrect: (f32, f32, f32, f32),
    ) -> Option<Bounds<Pixels>> {
        let cb = self.scroll.bounds_for_item(page)?;
        let (nx, ny, nw, nh) = nrect;
        let w = f32::from(cb.size.width);
        let h = f32::from(cb.size.height);
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        Some(Bounds::new(
            point(
                cb.origin.x + px(nx * w),
                cb.origin.y + self.scroll.offset().y + px(ny * h),
            ),
            gpui::size(px(nw * w), px(nh * h)),
        ))
    }

    /// The document's form fields, as enumerated at load — for a host driving
    /// field-to-field navigation (Tab order is the enumeration order: page,
    /// then document order). (`forms` feature.)
    #[cfg(feature = "forms")]
    pub fn form_fields(&self) -> &[FormField] {
        &self.form_fields
    }

    /// Scroll so `field`'s widget is comfortably on-screen, then return its
    /// fresh window-space bounds — what a host needs to seat an input on a
    /// field reached by Tab rather than by click. `None` before layout.
    /// (`forms` feature.)
    #[cfg(feature = "forms")]
    pub fn reveal_field(
        &mut self,
        field: &FormField,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (pw, ph) = *self.dims.get(field.page)?;
        if pw <= 0.0 || ph <= 0.0 {
            return None;
        }
        let (x0, y0, x1, y1) = field.rect;
        let nrect = (x0 / pw, 1.0 - y1 / ph, (x1 - x0) / pw, (y1 - y0) / ph);
        let cb = self.scroll.bounds_for_item(field.page)?;
        let vp = self.scroll.bounds();
        // Window-space y of the field at the current offset (bounds_for_item is
        // the unscrolled frame; window y = frame y + offset — see point_to_page).
        let field_top = f32::from(cb.origin.y) + nrect.1 * f32::from(cb.size.height);
        let field_h = nrect.3 * f32::from(cb.size.height);
        let off = f32::from(self.scroll.offset().y);
        let (vp_top, vp_bot) = (
            f32::from(vp.origin.y),
            f32::from(vp.origin.y) + f32::from(vp.size.height),
        );
        const MARGIN: f32 = 56.0;
        let win_y = field_top + off;
        let mut new_off = off;
        if win_y < vp_top + MARGIN {
            new_off = vp_top + MARGIN - field_top;
        } else if win_y + field_h > vp_bot - MARGIN {
            new_off = vp_bot - MARGIN - field_h - field_top;
        }
        let max = f32::from(self.scroll.max_offset().y);
        let new_off = new_off.clamp(-max.max(0.0), 0.0);
        if (new_off - off).abs() > 0.5 {
            self.scroll
                .set_offset(point(self.scroll.offset().x, px(new_off)));
            cx.notify();
        }
        self.field_screen_bounds(field.page, nrect)
    }

    /// Swap in a new version of the document — e.g. after a form-field write
    /// rewrote the file — keeping the scroll position, zoom, and view state.
    /// Re-parses off-thread; pages re-render as they come back on screen.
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
    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// Whether the most recent [`PdfView::unlock`] used a wrong password.
    pub fn unlock_failed(&self) -> bool {
        self.unlock_failed
    }

    /// Retry an encrypted PDF (see [`PdfView::is_locked`]) with `password`, reusing
    /// the bytes already read. Success renders the viewer; a wrong password sets
    /// [`PdfView::unlock_failed`] and leaves it locked. Emits [`PdfEvent::LockChanged`]
    /// either way so a host's password prompt can react.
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
    pub fn load_error(&self) -> Option<&SharedString> {
        self.load_error.as_ref()
    }

    /// Set the handler behind the failure pane's "Open in system viewer"
    /// button — a graceful hand-off for files hayro can't parse (unsupported
    /// encryption handlers, exotic features). Without one, the pane shows
    /// only the error text.
    pub fn set_on_open_external(&mut self, f: OpenExternalFn) {
        self.on_open_external = Some(f);
    }

    /// Set the highlights to draw — the host derives these from its own store (e.g.
    /// the markdown blocks that link this PDF). Pages with highlights extract their
    /// text layer lazily as they scroll into view, then each quote is located and
    /// boxed. (`markup` feature.)
    #[cfg(feature = "markup")]
    pub fn set_highlights(&mut self, highlights: Vec<Highlight>, cx: &mut Context<Self>) {
        self.highlights = highlights;
        cx.notify();
    }

    /// Set the handler invoked with a highlight's `id` when it's clicked (e.g. to jump
    /// to the source note). (`markup` feature.)
    #[cfg(feature = "markup")]
    pub fn set_on_highlight(&mut self, handler: HighlightClickFn) {
        self.on_highlight = Some(handler);
    }

    /// Set the handler invoked when a highlight's bottom-right canvas icon is clicked.
    #[cfg(feature = "markup")]
    pub fn set_on_canvas_badge(&mut self, handler: CanvasBadgeClickFn) {
        self.on_canvas_badge = Some(handler);
    }

    /// Set the handler invoked when a drag-selection finishes. (`markup` feature.)
    #[cfg(feature = "markup")]
    pub fn set_on_create_highlight(&mut self, handler: CreateHighlightFn) {
        self.on_create = Some(handler);
    }

    /// Set the rich annotation handler invoked for both text and box-content annotations.
    #[cfg(feature = "markup")]
    pub fn set_on_create_annotation(&mut self, handler: CreateAnnotationFn) {
        self.on_create_annotation = Some(handler);
    }

    /// Add the host's selection translation action to the floating selection pill.
    #[cfg(feature = "markup")]
    pub fn set_on_translate(&mut self, handler: TranslateSelectionFn) {
        self.on_translate = Some(handler);
    }

    /// Add the host's Ask-AI action to the floating selection pill.
    #[cfg(feature = "markup")]
    pub fn set_on_ask_ai(&mut self, handler: TranslateSelectionFn) {
        self.on_ask_ai = Some(handler);
    }

    /// Invoked when the user clears highlights over the current selection.
    #[cfg(feature = "markup")]
    pub fn set_on_clear_highlight(&mut self, handler: ClearHighlightFn) {
        self.on_clear_highlight = Some(handler);
    }

    /// Invoked when the user sends the current selection directly to a canvas.
    #[cfg(feature = "markup")]
    pub fn set_on_send_to_canvas(&mut self, handler: SendToCanvasFn) {
        self.on_send_to_canvas = Some(handler);
    }

    /// Subtract `erase_rects` from a stored highlight on `page` using the page's text runs.
    #[cfg(feature = "markup")]
    pub fn subtract_highlight_range(
        &self,
        page: usize,
        quote: &str,
        occurrence: usize,
        rects: &[NormRect],
        erase_rects: &[NormRect],
    ) -> Option<Vec<Selection>> {
        match self.page_text.get(&page) {
            Some(TextSlot::Ready(text)) => {
                text.subtract_selection(quote, occurrence, rects, erase_rects)
            }
            _ => None,
        }
    }

    #[cfg(feature = "markup")]
    fn resolve_selection(
        &self,
        sel: TextSelection,
        page_w: f32,
        page_h: f32,
    ) -> Option<(Selection, Vec<NormRect>)> {
        let Some(TextSlot::Ready(pt)) = self.page_text.get(&sel.page) else {
            return None;
        };
        if sel.is_box {
            let s = pt.select_in_rect(norm_rect_between(sel.start_pt, sel.end_pt))?;
            let obstacles = pt.obstacles_around(&s.rects);
            return Some((s, obstacles));
        }
        if let Some((a_run, f_run)) = sel.run_range {
            return pt.select_range_with_obstacles(a_run, f_run, page_w, page_h);
        }
        let c0 = pt.resolve_caret(sel.start_pt, None, None)?;
        let c1 = pt.resolve_caret(sel.end_pt, Some(c0.block_id), Some(c0.line_id))?;
        pt.select_range_with_obstacles(c0.run_index, c1.run_index, page_w, page_h)
    }

    /// Toggle highlight on the active drag/box selection (Ctrl+Shift+H):
    /// clears overlapping highlights if any exist, otherwise applies the active color.
    #[cfg(feature = "markup")]
    pub fn toggle_highlight_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(sel) = self.text_sel else {
            return false;
        };
        let pg = sel.page;
        let is_box = sel.is_box;
        let box_rect = norm_rect_between(sel.start_pt, sel.end_pt);
        let (pw, ph) = self.dims.get(pg).copied().unwrap_or((612.0, 792.0));
        let selection = self.resolve_selection(sel, pw, ph).map(|(s, _)| s);
        let erase_rects = selection.map_or_else(
            || if is_box { vec![box_rect] } else { Vec::new() },
            |s| s.rects,
        );
        if erase_rects.is_empty() {
            return false;
        }
        let overlaps_existing = self.highlights.iter().any(|h| {
            if h.page != pg || h.color.a <= 0.0 {
                return false;
            }
            let target_rects: Vec<NormRect> = if let Some(reg) = h.region {
                vec![reg]
            } else if !h.rects.is_empty() {
                h.rects.clone()
            } else if let Some(TextSlot::Ready(text)) = self.page_text.get(&pg) {
                text.locate(&h.quote, h.occurrence)
            } else {
                Vec::new()
            };
            target_rects
                .iter()
                .any(|tr| erase_rects.iter().any(|er| rects_overlap(*tr, *er)))
        });

        self.text_sel = None;
        self.palette_open = false;
        if overlaps_existing {
            if let Some(clear) = self.on_clear_highlight.clone() {
                clear(pg, erase_rects, is_box.then_some(box_rect), window, cx);
            }
            cx.notify();
        } else {
            let color = self.active_color_name();
            self.create_from_selection(sel, color, false, window, cx);
        }
        true
    }

    #[cfg(feature = "markup")]
    fn extract_selected_text(&self, sel: TextSelection) -> Option<String> {
        let Some(TextSlot::Ready(pt)) = self.page_text.get(&sel.page) else {
            return None;
        };
        if sel.is_box {
            pt.selected_text_in_rect(norm_rect_between(sel.start_pt, sel.end_pt))
        } else if let Some((a_run, f_run)) = sel.run_range {
            pt.selected_text_range(a_run, f_run)
        } else {
            pt.selected_text(sel.start_pt, sel.end_pt)
        }
    }

    /// Create a highlight/annotation from a completed [`TextSelection`].
    /// When `sel.is_box` is true, extracts effective content inside the dragged rectangle
    /// via `PageText::select_in_rect` (and falls back to the rectangular box region if
    /// no text glyphs exist inside the rectangle).
    #[cfg(feature = "markup")]
    fn create_from_selection(
        &mut self,
        sel: TextSelection,
        color_name: SharedString,
        open_comment: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pg = sel.page;
        let is_box = sel.is_box;
        let color_hsla = self
            .palette
            .iter()
            .find(|(n, _)| *n == color_name)
            .map(|(_, c)| *c)
            .unwrap_or_else(|| self.active_color_hsla());

        if is_box {
            let region = norm_rect_between(sel.start_pt, sel.end_pt);
            let parsed = match self.page_text.get(&pg) {
                Some(TextSlot::Ready(pt)) => pt.select_in_rect(region),
                _ => None,
            };
            let (quote, occurrence, rects) = match parsed {
                Some(s) => (s.quote, s.occurrence, s.rects),
                None => (String::new(), 0, vec![region]),
            };
            if let Some(cb) = self.on_create_annotation.clone() {
                cb(
                    pg,
                    quote,
                    occurrence,
                    rects,
                    Some(region),
                    color_name,
                    open_comment,
                    window,
                    cx,
                );
            } else if let Some(cb) = self.on_create_area.clone() {
                cb(pg, region, color_name, window, cx);
            } else {
                self.highlights.push(Highlight {
                    has_note: false,
                    has_canvas: false,
                    selected: false,
                    id: self.highlights.len() as u64 + 1,
                    page: pg,
                    quote,
                    occurrence,
                    color: color_hsla,
                    region: Some(region),
                    rects,
                });
            }
            cx.notify();
            return;
        }

        let (pw, ph) = self.dims.get(pg).copied().unwrap_or((612.0, 792.0));
        if let Some((parsed, _)) = self.resolve_selection(sel, pw, ph) {
            if let Some(cb) = self.on_create_annotation.clone() {
                cb(
                    pg,
                    parsed.quote,
                    parsed.occurrence,
                    parsed.rects,
                    None,
                    color_name,
                    open_comment,
                    window,
                    cx,
                );
            } else if let Some(cb) = self.on_create.clone() {
                cb(pg, parsed.quote, parsed.occurrence, color_name, window, cx);
            } else {
                self.highlights.push(Highlight {
                    has_note: false,
                    has_canvas: false,
                    selected: false,
                    id: self.highlights.len() as u64 + 1,
                    page: pg,
                    quote: parsed.quote,
                    occurrence: parsed.occurrence,
                    color: color_hsla,
                    region: None,
                    rects: parsed.rects,
                });
            }
        }
        cx.notify();
    }

    /// Arm or cancel rectangular selection for the next page drag.
    #[cfg(feature = "markup")]
    pub fn toggle_area_mode(&mut self, cx: &mut Context<Self>) {
        self.area_mode = !self.area_mode;
        self.sel_drag = None;
        cx.notify();
    }

    /// Set the handler invoked when an area (box) drag finishes. (`markup` feature.)
    #[cfg(feature = "markup")]
    pub fn set_on_create_area(&mut self, f: CreateAreaFn, _cx: &mut Context<Self>) {
        self.on_create_area = Some(f);
    }

    /// Set the highlight colors the picker offers, as `(label, fill)` pairs. The label
    /// is opaque to the viewer — it's echoed back via [`CreateHighlightFn`] so the host
    /// can store it (and map it back to a fill for [`set_highlights`]). (`markup`.)
    #[cfg(feature = "markup")]
    pub fn set_highlight_palette(
        &mut self,
        palette: Vec<(SharedString, Hsla)>,
        cx: &mut Context<Self>,
    ) {
        self.palette = palette;
        if self.active_color >= self.palette.len() {
            self.active_color = 0;
        }
        cx.notify();
    }

    /// The fill of the currently-selected palette color (default yellow if unset).
    #[cfg(feature = "markup")]
    fn active_color_hsla(&self) -> Hsla {
        self.palette
            .get(self.active_color)
            .map(|(_, c)| *c)
            .unwrap_or_else(|| hsla(0.14, 0.95, 0.55, 1.0))
    }

    /// The label of the currently-selected palette color (empty if unset).
    #[cfg(feature = "markup")]
    fn active_color_name(&self) -> SharedString {
        self.palette
            .get(self.active_color)
            .map(|(n, _)| n.clone())
            .unwrap_or_default()
    }

    /// Bring the requested highlight near the top of the viewport and briefly
    /// flash the page's highlights. Legacy highlights can resolve through the
    /// text layer once it is ready. (`markup` feature.)
    #[cfg(feature = "markup")]
    pub fn reveal_highlight(&mut self, page: usize, id: u64, cx: &mut Context<Self>) {
        if self.dims.is_empty() {
            // The document is still loading; apply the jump once it's measured.
            self.pending_reveal = Some(page);
            return;
        }
        let page = page.min(self.dims.len() - 1);
        let pw = self.page_width();
        let page_top = if page == 0 {
            0.0
        } else {
            page_top_y(&self.dims, pw, page)
        };
        let rect = self
            .highlights
            .iter()
            .find(|h| h.id == id && h.page == page)
            .and_then(|h| {
                h.region.or_else(|| h.rects.first().copied()).or_else(|| {
                    let TextSlot::Ready(text) = self.page_text.get(&page)? else {
                        return None;
                    };
                    text.locate(&h.quote, h.occurrence).first().copied()
                })
            });
        let y = rect.map_or(page_top, |rect| {
            let height = display_height(self.dims[page], pw);
            (page_top_y(&self.dims, pw, page) + rect.y * height - 48.0).max(0.0)
        });
        self.scroll.set_offset(point(px(0.0), px(-y)));
        // Flash, then clear after a beat (unless a newer reveal supersedes this one).
        self.flash = Some(page);
        self.flash_gen = self.flash_gen.wrapping_add(1);
        let token = self.flash_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1200))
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

    // ───────────────────────────── Find-in-PDF (search) ─────────────────────────────

    /// Toggle the find bar. On open, extract every page's text (off-thread, cached)
    /// and compute matches; on close, drop them. (`search` feature.)
    #[cfg(feature = "search")]
    pub fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = !self.search_open;
        if self.search_open {
            self.search_input
                .update(cx, |input, cx| input.focus(window, cx));
            if !self.search_query.trim().is_empty() {
                self.ensure_all_text(cx);
            }
            self.recompute_matches(true, cx);
            if let Some(i) = self.current_match {
                self.goto_match(i, cx);
            }
        } else {
            self.matches.clear();
            self.current_match = None;
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// Close the find bar and clear matches. (`search` feature.)
    #[cfg(feature = "search")]
    pub fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = false;
        self.matches.clear();
        self.current_match = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Re-run the search after the query changed: recompute matches and jump to the
    /// first one. (`search` feature.)
    #[cfg(feature = "search")]
    fn on_search_query_changed(&mut self, cx: &mut Context<Self>) {
        if !self.search_query.trim().is_empty() {
            self.ensure_all_text(cx);
        }
        self.recompute_matches(true, cx);
        if let Some(i) = self.current_match {
            self.goto_match(i, cx);
        }
    }

    /// Kick off text extraction for every page (idempotent, cached), so a search sees
    /// pages that were never scrolled into view. (`search` feature.)
    #[cfg(feature = "search")]
    fn ensure_all_text(&mut self, cx: &mut Context<Self>) {
        for p in 0..self.dims.len() {
            self.ensure_page_text(p, cx);
        }
    }

    /// Rebuild the match list from every page whose text is ready. With
    /// `reset_current`, focus the first match; otherwise keep the focused match (by
    /// page + position) across the rebuild, so a mid-sweep refresh doesn't jump. (`search`.)
    #[cfg(feature = "search")]
    fn recompute_matches(&mut self, reset_current: bool, cx: &mut Context<Self>) {
        let prev = if reset_current {
            None
        } else {
            self.current_match
                .and_then(|i| self.matches.get(i))
                .map(|m| (m.page, m.rects.first().map(|r| r.y).unwrap_or(0.0)))
        };
        self.matches.clear();
        let q = self.search_query.trim().to_string();
        if !q.is_empty() {
            for page in 0..self.dims.len() {
                if let Some(TextSlot::Ready(pt)) = self.page_text.get(&page) {
                    for rects in pt.find_matches(&q) {
                        if !rects.is_empty() {
                            self.matches.push(SearchMatch { page, rects });
                        }
                    }
                }
            }
        }
        self.current_match = if self.matches.is_empty() {
            None
        } else if let Some((pg, y)) = prev {
            self.matches
                .iter()
                .enumerate()
                .filter(|(_, m)| m.page == pg)
                .min_by(|(_, a), (_, b)| {
                    let da = (a.rects.first().map(|r| r.y).unwrap_or(0.0) - y).abs();
                    let db = (b.rects.first().map(|r| r.y).unwrap_or(0.0) - y).abs();
                    da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(i, _)| i)
                .or(Some(0))
        } else {
            // Fresh query: start from the page the user is on, not the document top.
            self.match_from_viewport()
        };
        cx.notify();
    }

    /// The index of the first match at or below the current viewport top, so opening
    /// the find bar (or editing the query) starts from the page being read rather than
    /// the start of the document. Wraps to the first match if none are below. Matches
    /// are in reading order, so the first one past the fold is just `position`. (`search`.)
    #[cfg(feature = "search")]
    fn match_from_viewport(&self) -> Option<usize> {
        if self.matches.is_empty() {
            return None;
        }
        let pw = self.page_width();
        let scroll_y = f32::from(-self.scroll.offset().y).max(0.0);
        let idx = self.matches.iter().position(|m| {
            let ry = m.rects.first().map(|r| r.y).unwrap_or(0.0);
            page_top_y(&self.dims, pw, m.page) + ry * display_height(self.dims[m.page], pw)
                >= scroll_y
        });
        Some(idx.unwrap_or(0))
    }

    /// Focus the next match (wrapping) and scroll to it. (`search` feature.)
    #[cfg(feature = "search")]
    pub fn next_match(&mut self, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len();
        let i = self.current_match.map_or(0, |c| (c + 1) % n);
        self.current_match = Some(i);
        self.goto_match(i, cx);
    }

    /// Focus the previous match (wrapping) and scroll to it. (`search` feature.)
    #[cfg(feature = "search")]
    pub fn prev_match(&mut self, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len();
        let i = self.current_match.map_or(0, |c| (c + n - 1) % n);
        self.current_match = Some(i);
        self.goto_match(i, cx);
    }

    /// Bring match `idx` into view — but only scroll if it isn't already comfortably
    /// visible, so starting a search on the page you're reading doesn't yank it around.
    /// When it does scroll, the match lands a little below the viewport top. (`search`.)
    #[cfg(feature = "search")]
    fn goto_match(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.dims.is_empty() {
            return;
        }
        let Some(m) = self.matches.get(idx) else {
            return;
        };
        let page = m.page.min(self.dims.len() - 1);
        let ry = m.rects.first().map(|r| r.y).unwrap_or(0.0);
        let rh = m.rects.first().map(|r| r.h).unwrap_or(0.0);
        let pw = self.page_width();
        let disp_h = display_height(self.dims[page], pw);
        let top = page_top_y(&self.dims, pw, page) + ry * disp_h;
        let bottom = top + rh * disp_h;
        let scroll_y = f32::from(-self.scroll.offset().y).max(0.0);
        let viewport_h = f32::from(self.scroll.bounds().size.height).max(1.0);
        if top < scroll_y + 8.0 || bottom > scroll_y + viewport_h - 8.0 {
            let y = (top - 80.0).max(0.0);
            self.scroll.set_offset(point(px(0.0), px(-y)));
        }
        cx.notify();
    }

    /// Map a window-space point to the page it's over and normalized page coords.
    ///
    /// Uses gpui's *actual* per-page laid-out bounds (`bounds_for_item`) rather than
    /// re-summing `display_height`. That sum drifts from gpui's pixel-snapped layout
    /// (~0.18px per Letter page), which by ~page 150 of a long PDF lands the highlight a
    /// couple of text rows off the cursor. `bounds_for_item` is in the scroll element's
    /// unscrolled frame, so the cursor is shifted by the scroll offset to match.
    /// (`markup` feature.)
    #[cfg(feature = "markup")]
    fn point_to_page(&self, pos: gpui::Point<gpui::Pixels>) -> Option<(usize, NormPoint)> {
        let probe_x = f32::from(pos.x) - f32::from(self.scroll.offset().x);
        let probe = f32::from(pos.y) - f32::from(self.scroll.offset().y);
        for i in 0..self.dims.len() {
            let Some(cb) = self.scroll.bounds_for_item(i) else {
                continue;
            };
            let top = f32::from(cb.origin.y);
            let h = f32::from(cb.size.height);
            if h > 0.0 && probe >= top && probe < top + h {
                let left = f32::from(cb.origin.x);
                let w = f32::from(cb.size.width).max(1.0);
                return Some((
                    i,
                    NormPoint {
                        x: ((probe_x - left) / w).clamp(0.0, 1.0),
                        y: ((probe - top) / h).clamp(0.0, 1.0),
                    },
                ));
            }
        }
        None
    }

    /// Map a window-space point onto `target_page`, clamped to `0.0..=1.0`, so an active
    /// drag never freezes when the pointer sweeps slightly into margins or outside the page edge.
    #[cfg(feature = "markup")]
    fn point_to_page_clamped(
        &self,
        pos: gpui::Point<gpui::Pixels>,
        target_page: usize,
    ) -> Option<NormPoint> {
        let cb = self.scroll.bounds_for_item(target_page)?;
        let h = f32::from(cb.size.height);
        if h <= 0.0 {
            return None;
        }
        let probe_x = f32::from(pos.x) - f32::from(self.scroll.offset().x);
        let probe_y = f32::from(pos.y) - f32::from(self.scroll.offset().y);
        let left = f32::from(cb.origin.x);
        let top = f32::from(cb.origin.y);
        let w = f32::from(cb.size.width).max(1.0);
        Some(NormPoint {
            x: ((probe_x - left) / w).clamp(0.0, 1.0),
            y: ((probe_y - top) / h).clamp(0.0, 1.0),
        })
    }

    /// Extract `page`'s text layer off-thread (cached), so its highlights can be
    /// located on the next frame. (`markup` feature.)
    #[cfg(feature = "markup")]
    fn ensure_page_text(&mut self, page: usize, cx: &mut Context<Self>) {
        if self.page_text.contains_key(&page) {
            return;
        }
        let Some(pdf) = self.pdf.clone() else {
            return;
        };
        self.page_text.insert(page, TextSlot::Loading);
        let generation = self.document_generation;
        cx.spawn(async move |this, cx| {
            let extracted = cx
                .background_executor()
                .spawn(async move { extract_page_text(&pdf, page) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.document_generation != generation {
                    return;
                }
                this.page_text.insert(
                    page,
                    match extracted {
                        Some(pt) => TextSlot::Ready(pt),
                        None => TextSlot::Failed,
                    },
                );
                cx.notify();
                // If a search is running and this was the last page to extract, fold in
                // its matches (keeping the focused one). Doing it once at the end keeps
                // the whole-document sweep from re-searching on every page.
                #[cfg(feature = "search")]
                if this.search_open
                    && !this.search_query.trim().is_empty()
                    && !this
                        .page_text
                        .values()
                        .any(|s| matches!(s, TextSlot::Loading))
                {
                    let first_match = this.current_match.is_none();
                    this.recompute_matches(false, cx);
                    if first_match && let Some(index) = this.current_match {
                        this.goto_match(index, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Free every rasterized page — CPU pixel buffer (by dropping the `Arc`s) *and*
    /// the GPU atlas texture. gpui caches one atlas texture per `RenderImage` on
    /// paint and only frees it via `drop_image`; a raw `ImageSource::Render` is never
    /// auto-evicted, so call this before dropping the view or the textures leak.
    pub fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for arc in std::mem::take(&mut self.pending_drops) {
            cx.drop_image(arc, Some(window));
        }
        for slot in std::mem::take(&mut self.pages) {
            if let Some(arc) = slot.image {
                cx.drop_image(arc, Some(window));
            }
        }
        for thumbnail in std::mem::take(&mut self.thumbnails).into_iter().flatten() {
            cx.drop_image(thumbnail, Some(window));
        }
    }

    /// Free the viewer's GPU textures but **keep** its rendered page bitmaps —
    /// for a host moving this view to a different window (e.g. a tab drag). The
    /// old window's textures are released now; the kept bitmaps re-upload
    /// wherever the view next paints, so its pages appear there immediately,
    /// with scroll, zoom, and (for an encrypted file) the unlocked state intact.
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
        // A manual zoom takes over from any active fit mode.
        self.fit = None;
        self.apply_zoom(zoom, cx);
    }

    fn apply_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        let z = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if (z - self.zoom).abs() < 0.001 {
            return;
        }
        let anchor = self.current_page_index();
        self.zoom = z;
        self.generation = self.generation.wrapping_add(1);
        self.go_to_page(anchor, cx);
        cx.notify();
    }

    /// Fit the whole current page inside the viewport (both axes). Sticky: re-fits
    /// as the viewer resizes, until a manual zoom (buttons, ⌘±/⌘0, [`set_zoom`])
    /// takes over.
    ///
    /// [`set_zoom`]: Self::set_zoom
    pub fn fit_page(&mut self, cx: &mut Context<Self>) {
        self.fit = Some(FitMode::Page);
        self.apply_fit(cx);
        cx.notify();
    }

    /// Compute + apply the zoom for the active fit mode against the current
    /// viewport. No-op before first layout (render re-applies once bounds are
    /// known) or with no fit active.
    fn apply_fit(&mut self, cx: &mut Context<Self>) {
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
        let avail_w = (vw - SCROLLBAR_W - 6.0).max(50.0);
        let (pw, ph) = self
            .dims
            .get(self.current_page_index())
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
        // ScrollHandle uses laid-out child bounds, avoiding page-height rounding drift
        // on long PDFs and keeping outline, link, thumbnail, and page-number jumps aligned.
        self.scroll.scroll_to_top_of_item(i);
        cx.notify();
    }

    pub fn flash_to_page(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.dims.is_empty() {
            self.pending_reveal = Some(index);
            return;
        }
        let i = index.min(self.dims.len() - 1);
        self.scroll.scroll_to_top_of_item(i);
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

    /// Set the handler invoked when a page bookmark is toggled.
    pub fn set_on_toggle_bookmark(&mut self, handler: ToggleBookmarkFn) {
        self.on_toggle_bookmark = Some(handler);
    }

    /// Whether a 0-based page index is currently bookmarked.
    pub fn is_page_bookmarked(&self, page: usize) -> bool {
        self.bookmarks.contains(&page)
    }

    /// Toggle the bookmark on a 0-based page index and notify the host.
    pub fn toggle_page_bookmark(
        &mut self,
        page: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if page >= self.dims.len() {
            return;
        }
        let bookmarked = if self.bookmarks.remove(&page) {
            false
        } else {
            self.bookmarks.insert(page);
            true
        };
        if let Some(cb) = self.on_toggle_bookmark.clone() {
            cb(page, bookmarked, window, cx);
        }
        if self.thumbnails_visible() {
            self.ensure_thumbnails(cx);
        }
        cx.notify();
    }

    /// Toggle the bookmark on the currently visible page.
    pub fn toggle_current_page_bookmark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.current_page_index();
        self.toggle_page_bookmark(page, window, cx);
    }

    /// Switch the active left sidebar view and remember the choice.
    pub fn set_outline_mode(&mut self, mode: OutlineMode, cx: &mut Context<Self>) {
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

    /// Toggle the unified left-hand outline panel (pages, bookmarks, directory).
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
    #[cfg(feature = "search")]
    pub fn is_search_open(&self) -> bool {
        self.search_open
    }

    /// Focus the PDF viewer so keyboard shortcuts work immediately.
    pub fn focus_viewer(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    fn effective_outline_mode(&self) -> OutlineMode {
        self.outline_mode
    }

    fn render_outline_nodes(
        &self,
        nodes: &[PdfOutlineNode],
        depth: usize,
        active_index: Option<usize>,
        style: PdfStyle,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let mut out = Vec::new();
        for node in nodes {
            let has_children = !node.children.is_empty();
            let collapsed = has_children && self.collapsed_outline.contains(&node.index);
            let is_active = active_index == Some(node.index)
                || (collapsed
                    && active_index.is_some_and(|target| node.contains_index(target)));
            let idx = node.index;
            let page = node.page;
            let muted = page.is_none();
            let row_bg = if is_active {
                style.hover
            } else {
                Hsla { a: 0.0, ..style.bg }
            };

            let chevron = if has_children {
                div()
                    .id(("pdf-outline-fold", idx))
                    .w(px(14.0))
                    .h(px(18.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .text_color(style.header_muted)
                    .hover(move |h| h.text_color(style.header_fg))
                    .cursor_pointer()
                    .child(
                        Icon::new(if collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .size(px(11.0)),
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        cx.stop_propagation();
                        if !this.collapsed_outline.remove(&idx) {
                            this.collapsed_outline.insert(idx);
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                div().w(px(14.0)).flex_shrink_0().into_any_element()
            };

            let mut row = div()
                .id(("pdf-toc", idx))
                .relative()
                .w_full()
                .px(px(6.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(row_bg)
                .flex()
                .flex_row()
                .items_start()
                .gap(px(4.0))
                .when(is_active, |r| {
                    r.child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .top(px(5.0))
                            .bottom(px(5.0))
                            .w(px(2.5))
                            .rounded(px(1.5))
                            .bg(style.accent),
                    )
                })
                .child(chevron)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .line_height(px(17.5))
                        .when(is_active, |t| t.font_weight(FontWeight::MEDIUM))
                        .text_color(if is_active {
                            style.header_fg
                        } else if muted {
                            style.header_muted
                        } else {
                            style.header_muted
                        })
                        .child(node.title.clone()),
                );

            if !muted {
                row = row
                    .cursor_pointer()
                    .hover(move |h| h.bg(style.hover).text_color(style.header_fg))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        if let Some(p) = page {
                            this.go_to_page(p, cx);
                        }
                    }));
            }

            let mut group = div().w_full().flex().flex_col().gap(px(1.0)).child(row);
            if has_children && !collapsed {
                let (ml, pl) = if depth < 3 { (12.0, 4.0) } else { (10.0, 2.0) };
                let children =
                    self.render_outline_nodes(&node.children, depth + 1, active_index, style, cx);
                group = group.child(
                    div()
                        .ml(px(ml))
                        .pl(px(pl))
                        .border_l_1()
                        .border_color(style.divider)
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .children(children),
                );
            }
            out.push(group.into_any_element());
        }
        out
    }

    fn thumbnails_visible(&self) -> bool {
        self.outline_open
            && matches!(
                self.effective_outline_mode(),
                OutlineMode::Thumbnails | OutlineMode::Bookmarks
            )
    }

    fn ensure_thumbnails(&mut self, cx: &mut Context<Self>) {
        if !self.thumbnails_visible() || self.dims.is_empty() || self.pdf.is_none() {
            return;
        }
        let wanted: BTreeSet<usize> = match self.effective_outline_mode() {
            OutlineMode::Thumbnails => {
                let offset = f32::from(-self.thumbnail_scroll.offset().y).max(0.0);
                let viewport_h = f32::from(self.thumbnail_scroll.bounds().size.height).max(500.0);
                let start = ((offset / THUMB_ROW_HEIGHT) as usize).saturating_sub(2);
                let end = (((offset + viewport_h) / THUMB_ROW_HEIGHT).ceil() as usize + 2)
                    .min(self.dims.len());
                (start..end).collect()
            }
            OutlineMode::Bookmarks => {
                let bookmarked: Vec<usize> = self
                    .bookmarks
                    .iter()
                    .copied()
                    .filter(|&page| page < self.dims.len())
                    .collect();
                let offset = f32::from(-self.bookmark_scroll.offset().y).max(0.0);
                let viewport_h = f32::from(self.bookmark_scroll.bounds().size.height).max(500.0);
                let start = ((offset / THUMB_ROW_HEIGHT) as usize).saturating_sub(2);
                let end = (((offset + viewport_h) / THUMB_ROW_HEIGHT).ceil() as usize + 2)
                    .min(bookmarked.len());
                bookmarked[start.min(end)..end].iter().copied().collect()
            }
            OutlineMode::Directory => return,
        };
        for (index, image) in self.thumbnails.iter_mut().enumerate() {
            if !wanted.contains(&index) {
                if let Some(image) = image.take() {
                    self.pending_drops.push(image);
                }
            }
        }
        let pdf = self
            .pdf
            .as_ref()
            .expect("loaded PDF has a document")
            .clone();
        let generation = self.document_generation;
        for index in wanted {
            if self.thumbnails[index].is_some() || self.thumbnail_loading[index] {
                continue;
            }
            self.thumbnail_loading[index] = true;
            let pdf = pdf.clone();
            let scale = THUMB_WIDTH / self.dims[index].0.max(1.0);
            cx.spawn(async move |this, cx| {
                let thumbnail = cx
                    .background_executor()
                    .spawn(async move { render_page_rehydratable(&pdf, index, scale) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.document_generation != generation {
                        return;
                    }
                    this.thumbnail_loading[index] = false;
                    match thumbnail {
                        Ok(image) if this.thumbnails_visible() => this.thumbnails[index] = Some(image),
                        Ok(_) => {}
                        Err(error) => log::error!("PDF thumbnail: {error}"),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn render_thumbnail_card(
        &self,
        id_prefix: &'static str,
        index: usize,
        current: usize,
        style: PdfStyle,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let (width, height) = self.dims[index];
        let max_w = (self.toc_width - 32.0).clamp(124.0, 172.0);
        let max_h = THUMB_ROW_HEIGHT - 16.0;
        let scale = (max_w / width.max(1.0)).min(max_h / height.max(1.0));
        let thumb_w = width * scale;
        let thumb_h = height * scale;
        let page = self.thumbnails[index].clone();
        let is_current = index == current;
        let is_bookmarked = self.bookmarks.contains(&index);
        let group_name = SharedString::from(format!("{id_prefix}-group-{index}"));
        let badge_bg = Hsla {
            a: if style.is_dark { 0.86 } else { 0.90 },
            ..style.surface
        };
        let bookmark_btn = div()
            .id(SharedString::from(format!("{id_prefix}-bm-{index}")))
            .absolute()
            .top(px(5.0))
            .right(px(5.0))
            .size(px(24.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(is_bookmarked, |btn| {
                btn.bg(badge_bg)
                    .border_1()
                    .border_color(Hsla { a: 0.35, ..style.accent })
                    .text_color(style.accent)
                    .hover(move |s| s.bg(style.accent_tint()))
            })
            .when(!is_bookmarked, |btn| {
                btn.opacity(0.0)
                    .group_hover(group_name.clone(), |s| s.opacity(1.0))
                    .bg(badge_bg)
                    .border_1()
                    .border_color(style.border)
                    .text_color(style.header_muted)
                    .hover(move |s| {
                        s.text_color(style.accent)
                            .border_color(Hsla { a: 0.4, ..style.accent })
                    })
            })
            .child(Icon::new(IconName::Bookmark).size(px(13.0)))
            .tooltip(self.tip(if is_bookmarked { "取消书签" } else { "添加书签" }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.toggle_page_bookmark(index, window, cx);
            }));

        let page_badge = div()
            .absolute()
            .left(px(6.0))
            .bottom(px(5.0))
            .px(px(6.0))
            .py(px(1.5))
            .rounded(px(4.0))
            .bg(badge_bg)
            .text_size(px(11.0))
            .font_weight(if is_current {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if is_current {
                style.accent
            } else {
                style.header_muted
            })
            .child(format!("{}", index + 1));

        let card_content = match page {
            Some(page) => img(page).w(px(thumb_w)).h(px(thumb_h)).into_any_element(),
            None => div()
                .w(px(thumb_w))
                .h(px(thumb_h))
                .flex()
                .items_center()
                .justify_center()
                .bg(style.placeholder_bg)
                .text_color(style.placeholder_fg)
                .child("…")
                .into_any_element(),
        };

        div()
            .id(SharedString::from(format!("{id_prefix}-{index}")))
            .group(group_name)
            .w_full()
            .h(px(THUMB_ROW_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(
                div()
                    .relative()
                    .w(px(thumb_w))
                    .h(px(thumb_h))
                    .rounded(px(6.0))
                    .when(is_current, |card| {
                        card.border_2().border_color(style.accent)
                    })
                    .when(!is_current, |card| {
                        card.border_1()
                            .border_color(style.border)
                            .hover(move |s| s.border_color(Hsla { a: 0.5, ..style.accent }))
                    })
                    .shadow(style.page_shadow())
                    .overflow_hidden()
                    .child(card_content)
                    .child(bookmark_btn)
                    .child(page_badge),
            )
            .on_click(cx.listener(move |this, _, _window, cx| this.go_to_page(index, cx)))
            .into_any_element()
    }

    /// Whether the document has an outline (bookmarks) to show.
    pub fn has_outline(&self) -> bool {
        !self.outline.is_empty()
    }

    /// Go to the next page.
    pub fn next_page(&mut self, cx: &mut Context<Self>) {
        self.go_to_page(self.current_page_index() + 1, cx);
    }

    /// Go to the previous page.
    pub fn prev_page(&mut self, cx: &mut Context<Self>) {
        self.go_to_page(self.current_page_index().saturating_sub(1), cx);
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
        if self.dims.is_empty() {
            return None;
        }
        let bounds = self.scroll.bounds();
        let viewport_h = f32::from(bounds.size.height);
        if viewport_h < 1.0 {
            return None; // not laid out yet (first frame)
        }
        let page_width = self.page_width();
        // Mirror the page column's layout: `py(PAGE_PAD_Y)` top + bottom, each page's
        // display height, and `PAGE_GAP` between pages.
        let content_h = 2.0 * PAGE_PAD_Y
            + self
                .dims
                .iter()
                .map(|d| display_height(*d, page_width))
                .sum::<f32>()
            + (self.dims.len().saturating_sub(1)) as f32 * PAGE_GAP;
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

    /// The topmost visible page index for the current scroll position.
    fn current_page_index(&self) -> usize {
        let scroll_y = f32::from(-self.scroll.offset().y);
        current_page(&self.dims, self.page_width(), scroll_y)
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

        // A host quality change invalidates every bitmap (new scale), like a zoom.
        let quality = (self.quality)().clamp(MIN_QUALITY, MAX_QUALITY);
        if (quality - self.last_quality).abs() > 0.01 {
            self.last_quality = quality;
            self.generation = self.generation.wrapping_add(1);
        }

        let page_width = self.page_width();
        let scale_factor = window.scale_factor();
        let scroll_y = f32::from(-self.scroll.offset().y);
        let viewport_h = f32::from(self.scroll.bounds().size.height);
        let (start, end) = keep_window(&self.dims, page_width, scroll_y, viewport_h);
        let generation = self.generation;

        // Extract the text layer (off-thread, cached) for visible pages that need it:
        // pages with highlights, so they can be located + drawn — and, while in
        // highlight mode, *every* visible page, so a drag can select text even on a
        // page that has no highlights yet. Before the early-out below, so an
        // already-rendered page still gets its text extracted.
        #[cfg(feature = "markup")]
        {
            let keep_text_start = start.saturating_sub(2);
            let keep_text_end = end.saturating_add(2);
            #[cfg(feature = "search")]
            let keep_all_text = self.search_open && !self.search_query.trim().is_empty();
            #[cfg(not(feature = "search"))]
            let keep_all_text = false;
            if !keep_all_text {
                let selected = self.text_sel.map(|s| s.page);
                let dragging = self.sel_drag.map(|d| d.page);
                self.page_text.retain(|&page, slot| {
                    matches!(slot, TextSlot::Loading)
                        || (keep_text_start..=keep_text_end).contains(&page)
                        || selected == Some(page)
                        || dragging == Some(page)
                });
            }
            for p in start..=end {
                self.ensure_page_text(p, cx);
            }
        }

        // Decide what to (re-)render and what to evict. A visible page renders if it
        // has no bitmap or a stale-generation one; it keeps showing the old bitmap
        // meanwhile. An off-window page drops its bitmap.
        let focus_page = current_page(&self.dims, page_width, scroll_y);
        let mut to_render: Option<usize> = None;
        for (i, slot) in self.pages.iter_mut().enumerate() {
            if (start..=end).contains(&i) {
                if !self.page_rendering
                    && slot.failed_gen != Some(generation)
                    && (slot.image.is_none() || slot.image_gen != generation)
                    && to_render.is_none_or(|other| i.abs_diff(focus_page) < other.abs_diff(focus_page))
                {
                    to_render = Some(i);
                }
            } else if let Some(arc) = slot.image.take() {
                cx.drop_image(arc, Some(window));
            }
        }
        let Some(i) = to_render else {
            return;
        };
        self.page_rendering = true;
        let pdf = self.pdf.clone().expect("loaded PDF");
        let scale = render_scale(page_width, scale_factor, quality, self.dims[i].0);
        cx.spawn(async move |this, cx| {
            let page = cx
                .background_executor()
                .spawn(async move { render_page_rehydratable(&pdf, i, scale) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.page_rendering = false;
                cx.notify();
                if this.generation != generation {
                    return;
                }
                let (s, e) = keep_window(
                    &this.dims,
                    this.page_width(),
                    f32::from(-this.scroll.offset().y),
                    f32::from(this.scroll.bounds().size.height),
                );
                let Some(slot) = this.pages.get_mut(i) else {
                    return; // The view released its page slots.
                };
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
        })
        .detach();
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

    /// Build a `.tooltip(..)` closure for a header control.
    fn tip(
        &self,
        text: impl Into<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let style_fn = self.style.clone();
        let text: SharedString = platform_keys(&text.into()).into();
        move |_window, cx| {
            let s = style_fn();
            let text = text.clone();
            cx.new(move |_| Tip {
                text,
                fg: s.header_fg,
                bg: s.surface,
                border: s.card_border,
                shadow: s.popover_shadow(),
            })
            .into()
        }
    }
}

impl EventEmitter<PdfEvent> for PdfView {}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A sticky fit mode re-fits when the viewport size changes (window or
        // sidebar resize) — and computes the first real fit once layout exists.
        let mut waiting_for_initial_fit = false;
        if self.fit.is_some() {
            let vp = self.scroll.bounds().size;
            let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
            if !self.dims.is_empty() && (vw <= 1.0 || vh <= 1.0) {
                waiting_for_initial_fit = true;
            } else if (vw - self.fit_viewport.0).abs() > 1.0 || (vh - self.fit_viewport.1).abs() > 1.0 {
                self.apply_fit(cx);
            }
        }
        let outline_progress = gpui_kit::base::transition_with_status(
            gpui::ElementId::from((
                "pdf-outline-drawer-motion",
                cx.entity_id().as_u64() as usize,
            )),
            if self.outline_open { 1.0_f32 } else { 0.0_f32 },
            gpui_kit::base::Transition::new(std::time::Duration::from_millis(200))
                .ease(gpui_kit::base::animation::ease_out_cubic),
            window,
            cx,
        )
        .value
        .clamp(0.0, 1.0);
        let outline_rendered = self.outline_open || outline_progress > 0.001;
        if self.thumbnails_visible() {
            self.ensure_thumbnails(cx);
        } else if !outline_rendered {
            for thumbnail in self.thumbnails.iter_mut().filter_map(Option::take) {
                self.pending_drops.push(thumbnail);
            }
        }
        // Keep only the on-screen pages rasterized for the current scroll position.
        if !waiting_for_initial_fit {
            self.ensure_window(window, cx);
        }
        let style = (self.style)();

        if let Some(err) = &self.load_error {
            return load_failed(style, err.clone(), self.on_open_external.clone())
                .into_any_element();
        }
        if self.dims.is_empty() {
            return loading(style).into_any_element();
        }

        let total = self.dims.len();
        let page_width = self.page_width();
        let current = current_page(&self.dims, page_width, f32::from(-self.scroll.offset().y));

        // Page slots are *direct* children of the scroll container (assembled below), so
        // `ScrollHandle::bounds_for_item(i)` yields page `i`'s real laid-out bounds —
        // which `point_to_page` maps the cursor against, instead of re-summing
        // `display_height`. That sum drifts from gpui's pixel-snapped layout (~0.18px per
        // Letter page → ~2 text rows off by page 150 of a long PDF).
        let page_hairline = Hsla {
            a: if style.is_dark { 0.14 } else { 0.06 },
            ..style.border
        };
        let mut slots: Vec<gpui::AnyElement> = Vec::with_capacity(self.dims.len());
        for (i, dim) in self.dims.iter().enumerate() {
            let disp_h = display_height(*dim, page_width);
            let slot = div()
                .relative()
                .cursor(if self.pan_drag.is_some() {
                    gpui::CursorStyle::ClosedHand
                } else {
                    gpui::CursorStyle::IBeam
                })
                // The scroll container is now a flex column, so pages must NOT shrink to
                // fit the viewport — keep their full height and let the column overflow.
                .flex_shrink_0()
                .w(px(page_width))
                .h(px(disp_h))
                .rounded(px(2.0))
                .border_1()
                .border_color(page_hairline)
                .shadow(style.page_shadow())
                .overflow_hidden();
            let slot = match self.pages.get(i).and_then(|s| s.image.as_ref()) {
                Some(image) => slot.child(img(image.clone()).w(px(page_width)).h(px(disp_h))),
                // No bitmap yet: a sized placeholder so layout is stable; it fills in
                // once rasterized.
                None => slot
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(style.placeholder_bg)
                    .child(
                        div()
                            .text_color(style.placeholder_fg)
                            .child(format!("Page {}", i + 1)),
                    ),
            };
            // Markup: paint text highlights as unified single-contour rounded silhouettes
            // (eliminating overlap darkening across lines & equations) while keeping
            // rectangular area highlights (`region`) as crisp rounded boxes.
            #[cfg(feature = "markup")]
            let slot = {
                let mut slot = slot;
                let flashing = self.flash == Some(i);
                let page_text_ready = match self.page_text.get(&i) {
                    Some(TextSlot::Ready(pt)) => Some(pt),
                    _ => None,
                };
                let page_line_em_px = page_text_ready.map(|pt| pt.median_em() * disp_h);

                // Collect single-contour silhouettes for all text highlights on this page
                // and paint them in one GPU canvas pass underneath clickable hit targets.
                let mut hl_silhouettes: Vec<(Vec<SilhouetteContour>, Hsla, Option<Hsla>)> =
                    Vec::new();
                let mut resolved_highlights: Vec<(&Highlight, Vec<NormRect>, bool, Hsla, Option<Hsla>)> =
                    Vec::new();

                for h in self.highlights.iter().filter(|h| h.page == i) {
                    let fill = Hsla {
                        a: h.color.a * if flashing { 0.6 } else { 0.35 },
                        ..h.color
                    };
                    let paint_fill = if flashing || h.selected {
                        if h.color.a > 0.0 {
                            Hsla {
                                a: (fill.a + 0.14).min(0.58),
                                ..fill
                            }
                        } else {
                            style.accent_tint()
                        }
                    } else {
                        fill
                    };
                    let paint_ring = if flashing || h.selected {
                        Some(if h.color.a > 0.0 {
                            Hsla { a: 0.78, ..h.color }
                        } else {
                            Hsla { a: 0.65, ..style.accent }
                        })
                    } else {
                        None
                    };

                    let is_region = h.region.is_some();
                    let rects: Vec<NormRect> = if let Some(r) = h.region {
                        vec![r]
                    } else if !h.rects.is_empty() {
                        h.rects.clone()
                    } else {
                        page_text_ready
                            .map(|pt| pt.locate(&h.quote, h.occurrence))
                            .unwrap_or_default()
                    };
                    if rects.is_empty() {
                        continue;
                    }
                    if !is_region {
                        let obstacles = page_text_ready
                            .map(|pt| pt.obstacles_around(&rects))
                            .unwrap_or_default();
                        let contours = build_highlight_silhouette(
                            &rects,
                            page_width,
                            disp_h,
                            page_line_em_px,
                            &obstacles,
                        );
                        if !contours.is_empty() {
                            hl_silhouettes.push((contours, paint_fill, paint_ring));
                        }
                    }
                    resolved_highlights.push((h, rects, is_region, paint_fill, paint_ring));
                }

                if !hl_silhouettes.is_empty() {
                    let shapes = Arc::new(hl_silhouettes);
                    slot = slot.child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, (), window, _| {
                                for (contours, fill, stroke) in shapes.iter() {
                                    paint_silhouette_contours(
                                        bounds.origin,
                                        contours,
                                        *fill,
                                        *stroke,
                                        window,
                                    );
                                }
                            },
                        )
                        .absolute()
                        .inset_0(),
                    );
                }

                for (h, rects, is_region, paint_fill, paint_ring) in resolved_highlights {
                    let rect_count = rects.len();
                    for (ri, r) in rects.into_iter().enumerate() {
                        let id = h.id;
                        let mut hl = div()
                            .id(gpui::SharedString::from(format!(
                                "pdf-hl-{i}-{}-{ri}",
                                h.id
                            )))
                            .absolute()
                            .left(px(r.x * page_width))
                            .top(px(r.y * disp_h))
                            .w(px(r.w * page_width))
                            .h(px(r.h * disp_h))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                if let Some(cb) = this.on_highlight.clone() {
                                    cb(id, event.click_count() >= 2, window, cx);
                                }
                            }));
                        // Region (box) highlights keep crisp rounded rectangles; text highlights
                        // were already painted above as a single unified silhouette.
                        if is_region {
                            hl = hl.rounded(px(2.0)).bg(paint_fill);
                            if let Some(ring) = paint_ring {
                                hl = hl.border_1().border_color(ring);
                            }
                        }
                        slot = slot.child(hl);
                        if ri + 1 == rect_count && (h.has_note || h.has_canvas) {
                            let base_color = if h.color.a > 0.0 {
                                h.color
                            } else {
                                style.accent
                            };
                            let subtle_color = Hsla {
                                a: if h.selected { 0.95 } else { 0.68 },
                                ..base_color
                            };
                            let hover_color = Hsla { a: 1.0, ..base_color };
                            let badge_top = ((r.y + r.h) * disp_h - 12.).max(2.);
                            let right_limit = page_width - if h.has_note && h.has_canvas { 31. } else { 16. };
                            let mut next_left = ((r.x + r.w) * page_width + 2.).min(right_limit).max(0.);
                            if h.has_note {
                                slot = slot.child(
                                    div()
                                        .id(("pdf-note", id as usize))
                                        .absolute()
                                        .left(px(next_left))
                                        .top(px(badge_top))
                                        .size(px(14.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(subtle_color)
                                        .hover(move |s| s.text_color(hover_color))
                                        .child(Icon::new(IconName::MessageSquareText).size(px(12.)))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                            if let Some(cb) = this.on_highlight.clone() {
                                                cb(id, event.click_count() >= 2, window, cx);
                                            }
                                        })),
                                );
                                next_left += 15.;
                            }
                            if h.has_canvas {
                                slot = slot.child(
                                    div()
                                        .id(("pdf-canvas-badge", id as usize))
                                        .absolute()
                                        .left(px(next_left))
                                        .top(px(badge_top))
                                        .size(px(14.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(subtle_color)
                                        .hover(move |s| s.text_color(hover_color))
                                        .child(Icon::new(IconName::LayoutGrid).size(px(11.5)))
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some(cb) = this.on_canvas_badge.clone() {
                                                cb(id, window, cx);
                                            }
                                        })),
                                );
                            }
                        }
                    }
                }
                // Live drag feedback + finished selection + Chrome-style floating action bar.
                let active_sel = self
                    .sel_drag
                    .map(|d| {
                        (
                            TextSelection {
                                page: d.page,
                                start_pt: d.start_pt,
                                end_pt: d.current_pt,
                                is_box: self.box_drag,
                                run_range: d.anchor_run.zip(d.focus_run),
                            },
                            true,
                        )
                    })
                    .or_else(|| self.text_sel.map(|s| (s, false)));
                if let Some((sel_state, is_dragging)) = active_sel
                    && sel_state.page == i
                {
                    let is_box = sel_state.is_box;
                    let box_rect = norm_rect_between(sel_state.start_pt, sel_state.end_pt);
                    let resolved = self.resolve_selection(sel_state, page_width, disp_h);
                    let has_text = resolved
                        .as_ref()
                        .is_some_and(|(selected, _)| !selected.quote.trim().is_empty());
                    let occurrence = resolved
                        .as_ref()
                        .map_or(0, |(selected, _)| selected.occurrence);
                    let (rects, obstacles) = match resolved {
                        Some((selected, obstacles)) => (selected.rects, obstacles),
                        None => (
                            if is_box { vec![box_rect] } else { Vec::new() },
                            Vec::new(),
                        ),
                    };
                    if is_box {
                        slot = slot.child(
                            div()
                                .absolute()
                                .left(px(box_rect.x * page_width))
                                .top(px(box_rect.y * disp_h))
                                .w(px(box_rect.w * page_width))
                                .h(px(box_rect.h * disp_h))
                                .rounded(px(2.0))
                                .border_1()
                                .border_color(hsla(0.58, 0.9, 0.45, 0.85))
                                .bg(hsla(0.58, 0.9, 0.55, 0.08)),
                        );
                        for r in &rects {
                            slot = slot.child(
                                div()
                                    .absolute()
                                    .left(px(r.x * page_width))
                                    .top(px(r.y * disp_h))
                                    .w(px(r.w * page_width))
                                    .h(px(r.h * disp_h))
                                    .rounded(px(1.0))
                                    .bg(hsla(0.58, 0.9, 0.55, 0.32)),
                            );
                        }
                    } else if !rects.is_empty() {
                        let contours = Arc::new(build_highlight_silhouette(
                            &rects,
                            page_width,
                            disp_h,
                            page_line_em_px,
                            &obstacles,
                        ));
                        let sel_fill = hsla(0.58, 0.9, 0.55, 0.32);
                        slot = slot.child(
                            canvas(
                                |_, _, _| {},
                                move |bounds, (), window, _| {
                                    paint_silhouette_contours(
                                        bounds.origin,
                                        &contours,
                                        sel_fill,
                                        None,
                                        window,
                                    );
                                },
                            )
                            .absolute()
                            .inset_0(),
                        );
                    }
                    // A completed selection offers explicit actions without writing anything.
                    if !is_dragging && !rects.is_empty() {
                        let min_x = rects.iter().map(|r| r.x).fold(1.0_f32, f32::min);
                        let min_y = rects.iter().map(|r| r.y).fold(1.0_f32, f32::min);
                        let est_pill_w = if has_text { 210.0 } else { 100.0 };
                        let pill_left =
                            (min_x * page_width).clamp(8.0, (page_width - est_pill_w).max(8.0));
                        let pill_top = if min_y * disp_h > 46.0 {
                            min_y * disp_h - 42.0
                        } else {
                            (min_y * disp_h + 24.0).min((disp_h - 44.0).max(8.0))
                        };
                        let accent_tint = style.accent_tint();
                        let pill_btn = |id: SharedString, active: bool| {
                            div()
                                .id(id)
                                .w(px(28.0))
                                .h(px(28.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .when(active, move |s| {
                                    s.bg(accent_tint)
                                        .text_color(style.accent)
                                        .hover(move |h| h.bg(accent_tint))
                                        .active(move |a| a.bg(style.pressed))
                                })
                                .when(!active, move |s| {
                                    s.text_color(style.header_fg)
                                        .hover(move |h| h.bg(style.hover))
                                        .active(move |a| a.bg(style.pressed))
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        };
                        let active_hl_color = self.active_color_hsla();
                        let mut pill = div()
                            .id(SharedString::from(format!("pdf-sel-pill-{i}")))
                            .h(px(36.0))
                            .px(px(6.0))
                            .rounded(px(18.0))
                            .bg(style.surface)
                            .border_1()
                            .border_color(style.card_border)
                            .shadow(style.popover_shadow())
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            });

                        pill = pill
                            .child(
                                pill_btn(
                                    SharedString::from(format!("pdf-sel-hl-{i}")),
                                    self.palette_open,
                                )
                                .flex_col()
                                .gap(px(1.5))
                                .child(Icon::new(IconName::Highlighter).size(px(13.0)))
                                .child(
                                    div()
                                        .w(px(14.0))
                                        .h(px(2.5))
                                        .rounded(px(1.5))
                                        .bg(active_hl_color),
                                )
                                .tooltip(self.tip("荧光高亮"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.palette_open = !this.palette_open;
                                    cx.notify();
                                })),
                            )
                            .child(div().w(px(1.0)).h(px(16.0)).mx(px(2.0)).bg(style.divider))
                            .child(
                                pill_btn(SharedString::from(format!("pdf-sel-comment-{i}")), false)
                                    .child(Icon::new(IconName::MessageSquarePlus).size(px(14.0)))
                                    .tooltip(self.tip("添加批注"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.text_sel = None;
                                        this.palette_open = false;
                                        let color = this.active_color_name();
                                        this.create_from_selection(
                                            sel_state,
                                            color,
                                            true,
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .when(has_text, |pill| {
                                pill.child(
                                    pill_btn(
                                        SharedString::from(format!("pdf-sel-copy-{i}")),
                                        false,
                                    )
                                    .child(Icon::new(IconName::Copy).size(px(14.0)))
                                    .tooltip(self.tip("复制"))
                                    .on_click(cx.listener(move |this, _, _window, cx| {
                                        if let Some(text) = this.extract_selected_text(sel_state) {
                                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                                text,
                                            ));
                                        }
                                        this.text_sel = None;
                                        this.palette_open = false;
                                        cx.notify();
                                    })),
                                )
                            });
                        if has_text && let Some(translate) = self.on_translate.clone() {
                            pill = pill.child(
                                pill_btn(
                                    SharedString::from(format!("pdf-sel-translate-{i}")),
                                    false,
                                )
                                .child(Icon::new(IconName::Languages).size(px(14.0)))
                                .tooltip(self.tip("翻译"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(text) = this.extract_selected_text(sel_state)
                                        && !text.trim().is_empty()
                                    {
                                        translate(text, window, cx);
                                    }
                                    this.text_sel = None;
                                    this.palette_open = false;
                                    cx.notify();
                                })),
                            );
                        }
                        if has_text && let Some(ask_ai) = self.on_ask_ai.clone() {
                            pill = pill.child(
                                pill_btn(
                                    SharedString::from(format!("pdf-sel-ask-ai-{i}")),
                                    false,
                                )
                                .child(Icon::new(IconName::Sparkles).size(px(14.0)))
                                .tooltip(self.tip("问 AI"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(text) = this.extract_selected_text(sel_state)
                                        && !text.trim().is_empty()
                                    {
                                        ask_ai(text, window, cx);
                                    }
                                    this.text_sel = None;
                                    this.palette_open = false;
                                    cx.notify();
                                })),
                            );
                        }

                        if let Some(send_canvas) = self.on_send_to_canvas.clone() {
                            let canvas_rects = rects.clone();
                            let canvas_region = is_box.then_some(box_rect);
                            pill = pill.child(
                                pill_btn(
                                    SharedString::from(format!("pdf-sel-canvas-{i}")),
                                    false,
                                )
                                .child(Icon::new(IconName::LayoutGrid).size(px(14.0)))
                                .tooltip(self.tip("添加到画布"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let quote = this
                                        .extract_selected_text(sel_state)
                                        .unwrap_or_default();
                                    send_canvas(
                                        sel_state.page,
                                        quote,
                                        occurrence,
                                        canvas_rects.clone(),
                                        canvas_region,
                                        window,
                                        cx,
                                    );
                                    this.text_sel = None;
                                    this.palette_open = false;
                                    cx.notify();
                                })),
                            );
                        }

                        let animated_pill = pill.with_animation(
                            SharedString::from(format!(
                                "pdf-sel-pill-enter-{i}-{}-{}",
                                f32::from(pill_left).to_bits(),
                                f32::from(pill_top).to_bits()
                            )),
                            Animation::new(std::time::Duration::from_millis(160)),
                            |el, t| {
                                let geometry =
                                    gpui_kit::base::animation::cubic_bezier(0.22, 1.0, 0.36, 1.0)(t);
                                let opacity = (t * 160.0 / 140.0).clamp(0.0, 1.0);
                                el.relative()
                                    .top(px(-3.0 * (1.0 - geometry)))
                                    .opacity(opacity)
                            },
                        );
                        let mut stack = div()
                            .absolute()
                            .left(px(pill_left))
                            .top(px(pill_top))
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(6.0))
                            .child(animated_pill);

                        if self.palette_open {
                            let erase_rects = rects.clone();
                            let erase_box = is_box.then_some(box_rect);
                            let mut swatches_row = div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0));
                            for (ci, (cname, cfill)) in self.palette.iter().enumerate() {
                                let cname = cname.clone();
                                let cfill = *cfill;
                                let selected = ci == self.active_color;
                                swatches_row = swatches_row.child(
                                    div()
                                        .id(SharedString::from(format!("pdf-sel-color-{i}-{ci}")))
                                        .size(px(18.0))
                                        .rounded(px(9.0))
                                        .bg(cfill)
                                        .border_2()
                                        .border_color(if selected {
                                            style.header_fg
                                        } else {
                                            style.surface
                                        })
                                        .hover(move |s| s.border_color(style.header_fg))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.active_color = ci;
                                            this.text_sel = None;
                                            this.palette_open = false;
                                            this.create_from_selection(
                                                sel_state,
                                                cname.clone(),
                                                false,
                                                window,
                                                cx,
                                            );
                                        })),
                                );
                            }
                            let clear_handler = self.on_clear_highlight.clone();
                            let tray = div()
                                .id(SharedString::from(format!("pdf-sel-palette-{i}")))
                                .px(px(9.0))
                                .pt(px(4.0))
                                .pb(px(7.0))
                                .rounded(px(9.0))
                                .bg(style.surface)
                                .border_1()
                                .border_color(style.card_border)
                                .shadow(style.popover_shadow())
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .line_height(px(14.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(style.header_muted)
                                                .child("荧光笔"),
                                        )
                                        .when_some(clear_handler, |row, clear| {
                                            row.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "pdf-sel-clear-{i}"
                                                    )))
                                                    .px(px(4.0))
                                                    .py(px(1.0))
                                                    .rounded(px(4.0))
                                                    .hover(move |s| s.bg(style.hover))
                                                    .active(move |s| s.bg(style.pressed))
                                                    .text_size(px(11.0))
                                                    .line_height(px(14.0))
                                                    .text_color(style.header_muted)
                                                    .cursor_pointer()
                                                    .child("清除")
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.text_sel = None;
                                                            this.palette_open = false;
                                                            clear(
                                                                sel_state.page,
                                                                erase_rects.clone(),
                                                                erase_box,
                                                                window,
                                                                cx,
                                                            );
                                                            cx.notify();
                                                        },
                                                    )),
                                            )
                                        }),
                                )
                                .child(swatches_row);
                            stack = stack.child(tray);
                        }

                        slot = slot.child(stack);
                    }
                }
                // Find-in-PDF: box every match on this page; emphasize the focused one.
                #[cfg(feature = "search")]
                for (mi, m) in self.matches.iter().enumerate() {
                    if m.page != i {
                        continue;
                    }
                    let current = self.current_match == Some(mi);
                    let fill = hsla(0.09, 0.95, 0.5, if current { 0.55 } else { 0.3 });
                    for r in &m.rects {
                        let mut b = div()
                            .absolute()
                            .left(px(r.x * page_width))
                            .top(px(r.y * disp_h))
                            .w(px(r.w * page_width))
                            .h(px(r.h * disp_h))
                            .rounded(px(1.0))
                            .bg(fill);
                        if current {
                            b = b.border_1().border_color(hsla(0.09, 0.95, 0.4, 0.95));
                        }
                        slot = slot.child(b);
                    }
                }
                slot
            };
            // Clickable link annotations: transparent overlays that navigate on click
            // (internal page jump or external URL), with a faint hover so they read as
            // links. Coordinates are normalized to the page, like highlights.
            let mut slot = slot;
            if let Some(links) = self.links.get(i) {
                for (li, link) in links.iter().enumerate() {
                    let target = link.target.clone();
                    slot = slot.child(
                        div()
                            .id(SharedString::from(format!("pdf-link-{i}-{li}")))
                            .absolute()
                            .left(px(link.x * page_width))
                            .top(px(link.y * disp_h))
                            .w(px(link.w * page_width))
                            .h(px(link.h * disp_h))
                            .rounded(px(2.0))
                            .cursor_pointer()
                            .hover(|h| h.bg(hsla(0.58, 0.9, 0.55, 0.12)))
                            .on_click(cx.listener(move |this, _, _window, cx| match &target {
                                LinkTarget::Page(p) => this.go_to_page(*p, cx),
                                LinkTarget::Uri(u) => cx.open_url(u),
                            })),
                    );
                }
            }
            // Form-field widgets (forms): transparent click targets like links,
            // with a faint hover so a fillable field reads as interactive. A
            // click emits FieldClicked with the widget's live window bounds —
            // the host toggles/seats an input and writes via set_form_value.
            #[cfg(feature = "forms")]
            {
                let (pw_pt, ph_pt) = self.dims[i];
                for (fi, field) in self.form_fields.iter().enumerate() {
                    if field.page != i || pw_pt <= 0.0 || ph_pt <= 0.0 {
                        continue;
                    }
                    let (x0, y0, x1, y1) = field.rect;
                    let (nx, ny) = (x0 / pw_pt, 1.0 - y1 / ph_pt);
                    let (nw, nh) = ((x1 - x0) / pw_pt, (y1 - y0) / ph_pt);
                    let f = field.clone();
                    slot = slot.child(
                        div()
                            .id(SharedString::from(format!("pdf-field-{i}-{fi}")))
                            .absolute()
                            .left(px(nx * page_width))
                            .top(px(ny * disp_h))
                            .w(px(nw * page_width))
                            .h(px(nh * disp_h))
                            .rounded(px(2.0))
                            .cursor_pointer()
                            .hover(|h| h.bg(hsla(0.25, 0.8, 0.5, 0.12)))
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                if let Some(bounds) =
                                    this.field_screen_bounds(f.page, (nx, ny, nw, nh))
                                {
                                    cx.emit(PdfEvent::FieldClicked {
                                        field: f.clone(),
                                        bounds,
                                    });
                                }
                            })),
                    );
                }
            }
            #[cfg(feature = "markup")]
            let slot = if self.flash == Some(i) {
                slot.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_2()
                        .border_color(hsla(0.14, 0.92, 0.50, 0.78))
                        .bg(hsla(0.14, 0.92, 0.55, 0.05)),
                )
            } else {
                slot
            };
            slots.push(slot.into_any_element());
        }

        // Bottom-right floating control capsule:
        // [ <  1 / 13  >  |  −  100%  +  |  100% ]
        // Aligns with Folio's Canvas & Image viewers (click middle % -> Fit Page,
        // click 100% -> reset to 100%), with compact PDF page nav beside it.
        let counter_label = match &self.page_input {
            Some(buf) => format!("{buf}| / {total}"),
            None => format!("{} / {total}", current + 1),
        };
        let editing = self.page_input.is_some();
        let zoom_percent = (self.zoom * 100.0).round() as i32;
        let is_actual_100 = zoom_percent == 100 && self.fit.is_none();
        let capsule_sep = || div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(style.divider);

        let bottom_right_capsule = div()
            .id("pdf-bottom-right-controls")
            .absolute()
            .bottom(px(14.0))
            .right(px(14.0))
            .h(px(32.0))
            .px(px(6.0))
            .rounded(px(8.0))
            .bg(style.surface)
            .border_1()
            .border_color(style.card_border)
            .shadow(style.popover_shadow())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("pdf-page-nav-zone")
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _window, cx| {
                        if ev.modifiers.control {
                            return;
                        }
                        if matches!(ev.touch_phase, gpui::TouchPhase::Ended) {
                            this.page_wheel_accum = 0.0;
                            cx.stop_propagation();
                            return;
                        }
                        match wheel_page_step(ev.delta, &mut this.page_wheel_accum) {
                            step if step > 0 => this.next_page(cx),
                            step if step < 0 => this.prev_page(cx),
                            _ => {}
                        }
                        cx.stop_propagation();
                    }))
                    .child(
                        self.icon_control("pdf-prev", IconName::ChevronLeft, false)
                            .size(px(22.0))
                            .rounded(px(5.0))
                            .on_click(cx.listener(|this, _, _window, cx| this.prev_page(cx)))
                            .tooltip(self.tip("上一页 (PageUp)")),
                    )
                    .child(
                        div()
                            .id("pdf-page-counter")
                            .h(px(22.0))
                            .min_w(px(46.0))
                            .px(px(6.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(editing, |el| el.border_1().border_color(style.accent))
                            .text_size(px(11.5))
                            .text_color(if editing {
                                style.header_fg
                            } else {
                                style.header_muted
                            })
                            .cursor_pointer()
                            .hover(move |s| s.bg(style.hover).text_color(style.header_fg))
                            .child(counter_label)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.page_input.get_or_insert_with(String::new);
                                window.focus(&this.focus, cx);
                                cx.notify();
                            }))
                            .tooltip(self.tip("点击输入页码跳转 · 滚轮翻页 (Enter 确认，Esc 取消)")),
                    )
                    .child(
                        self.icon_control("pdf-next", IconName::ChevronRight, false)
                            .size(px(22.0))
                            .rounded(px(5.0))
                            .on_click(cx.listener(|this, _, _window, cx| this.next_page(cx)))
                            .tooltip(self.tip("下一页 (PageDown)")),
                    )
                    .child({
                        let bookmarked = !self.dims.is_empty() && self.is_page_bookmarked(current);
                        self.icon_control("pdf-toggle-bookmark", IconName::Bookmark, bookmarked)
                            .size(px(22.0))
                            .rounded(px(5.0))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_current_page_bookmark(window, cx)
                            }))
                            .tooltip(self.tip(if bookmarked {
                                if cfg!(target_os = "macos") {
                                    "取消当前页书签 (⌘D)"
                                } else {
                                    "取消当前页书签 (Ctrl+D)"
                                }
                            } else if cfg!(target_os = "macos") {
                                "收藏当前页书签 (⌘D)"
                            } else {
                                "收藏当前页书签 (Ctrl+D)"
                            }))
                    }),
            )
            .child(capsule_sep())
            .child(
                self.icon_control("pdf-zoom-out", IconName::Minus, false)
                    .size(px(22.0))
                    .rounded(px(5.0))
                    .on_click(cx.listener(|this, _, _window, cx| this.zoom_out(cx)))
                    .tooltip(self.tip("缩小 (⌘−)")),
            )
            .child(
                div()
                    .id("pdf-zoom-fit-page")
                    .h(px(22.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .text_color(if self.fit == Some(FitMode::Page) {
                        style.accent
                    } else {
                        style.header_muted
                    })
                    .hover(move |s| s.bg(style.hover).text_color(style.header_fg))
                    .on_click(cx.listener(|this, _, _window, cx| this.fit_page(cx)))
                    .tooltip(self.tip("适应页面"))
                    .child(format!("{zoom_percent}%")),
            )
            .child(
                self.icon_control("pdf-zoom-in", IconName::Plus, false)
                    .size(px(22.0))
                    .rounded(px(5.0))
                    .on_click(cx.listener(|this, _, _window, cx| this.zoom_in(cx)))
                    .tooltip(self.tip(if cfg!(target_os = "macos") {
                        "放大 (⌘+)"
                    } else {
                        "放大 (Ctrl+=)"
                    })),
            )
            .child(capsule_sep())
            .child(
                div()
                    .id("pdf-zoom-100")
                    .h(px(22.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.5))
                    .when(is_actual_100, |btn| {
                        btn.cursor_default()
                            .text_color(style.header_muted)
                            .opacity(0.5)
                    })
                    .when(!is_actual_100, |btn| {
                        btn.cursor_pointer()
                            .text_color(style.header_fg)
                            .hover(move |s| s.bg(style.hover))
                            .on_click(cx.listener(|this, _, _window, cx| this.reset_zoom(cx)))
                    })
                    .tooltip(self.tip("实际大小 100% (⌘0)"))
                    .child("100%"),
            );

        let root = div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_row()
            .bg(style.canvas_bg)
            // Left click on text -> text cursor selection; left click on blank space (or Alt+drag)
            // -> rectangular box selection. Right drag -> hand pan.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseDownEvent, window, cx| {
                    if this.page_input.is_some() {
                        this.page_input = None;
                        cx.notify();
                    }
                    #[cfg(feature = "markup")]
                    {
                        this.text_sel = None;
                        this.palette_open = false;
                        if let Some((pg, n)) = this.point_to_page(_ev.position) {
                            let on_text = match this.page_text.get(&pg) {
                                Some(TextSlot::Ready(pt)) => pt.hits_text(n),
                                _ => true,
                            };
                            this.box_drag = this.area_mode || _ev.modifiers.alt || !on_text;
                            window.focus(&this.focus, cx);
                            this.ensure_page_text(pg, cx);
                            let initial_caret = if !this.box_drag {
                                match this.page_text.get(&pg) {
                                    Some(TextSlot::Ready(pt)) => pt.resolve_caret(n, None, None),
                                    _ => None,
                                }
                            } else {
                                None
                            };
                            this.sel_drag = Some(DragSelection {
                                page: pg,
                                start_pt: n,
                                current_pt: n,
                                start_screen: _ev.position,
                                current_screen: _ev.position,
                                anchor_run: initial_caret.map(|c| c.run_index),
                                focus_run: initial_caret.map(|c| c.run_index),
                                preferred_block: initial_caret.map(|c| c.block_id),
                                previous_line: initial_caret.map(|c| c.line_id),
                            });
                        }
                        cx.notify();
                    }
                    #[cfg(not(feature = "markup"))]
                    window.focus(&this.focus, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    if this.page_input.is_some() {
                        this.page_input = None;
                    }
                    #[cfg(feature = "markup")]
                    {
                        this.text_sel = None;
                        this.palette_open = false;
                    }
                    window.focus(&this.focus, cx);
                    this.pan_drag = Some((ev.position, this.scroll.offset()));
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let key = ev.keystroke.key.as_str();
                // Page-number entry mode swallows keys until Enter/Esc.
                if this.page_input.is_some() {
                    match key {
                        "escape" => {
                            this.page_input = None;
                            cx.notify();
                        }
                        "enter" => {
                            let n = this
                                .page_input
                                .as_deref()
                                .and_then(|s| s.trim().parse::<usize>().ok());
                            this.page_input = None;
                            if let Some(n) = n
                                && !this.dims.is_empty()
                            {
                                this.go_to_page(n.saturating_sub(1).min(this.dims.len() - 1), cx);
                            }
                            cx.notify();
                        }
                        "backspace" => {
                            if let Some(b) = this.page_input.as_mut() {
                                b.pop();
                            }
                            cx.notify();
                        }
                        k if k.len() == 1 && k.chars().all(|c| c.is_ascii_digit()) => {
                            if let Some(b) = this.page_input.as_mut()
                                && b.len() < 7
                            {
                                b.push_str(k);
                            }
                            cx.notify();
                        }
                        _ => {}
                    }
                    return;
                }
                let secondary = ev.keystroke.modifiers.secondary(cx);
                // ⌘⌥G: jump to a page (focus the page-number field to type into).
                if secondary && ev.keystroke.modifiers.alt && key == "g" {
                    this.page_input.get_or_insert_with(String::new);
                    cx.notify();
                    return;
                }
                // ⌘D / Ctrl+D: toggle bookmark on current page.
                if secondary && !ev.keystroke.modifiers.alt && !ev.keystroke.modifiers.shift && key == "d" {
                    this.toggle_current_page_bookmark(window, cx);
                    return;
                }
                #[cfg(feature = "search")]
                {
                    // ⌘F toggles the find bar; ⌘G / ⌘⇧G step matches (bar open or not).
                    if secondary && key == "f" {
                        this.toggle_search(window, cx);
                        return;
                    }
                    if secondary && key == "g" {
                        if ev.keystroke.modifiers.shift {
                            this.prev_match(cx);
                        } else {
                            this.next_match(cx);
                        }
                        return;
                    }
                    // While the bar is open, type to edit the query and Enter/⇧Enter to
                    // step matches. Keys we don't consume (arrows, PageUp/Down…) fall
                    // through, so the page still scrolls with the bar open.
                    if this.search_open {
                        match key {
                            "escape" => {
                                this.close_search(window, cx);
                                return;
                            }
                            _ => {}
                        }
                    }
                }
                // ⌘⇧H: toggle highlight mode.
                #[cfg(feature = "markup")]
                if secondary && ev.keystroke.modifiers.shift && key == "h" {
                    if let Some(sel) = this.text_sel.take() {
                        this.palette_open = false;
                        let color = this.active_color_name();
                        this.create_from_selection(sel, color, false, window, cx);
                    }
                    return;
                }
                #[cfg(feature = "markup")]
                if key == "escape" && (this.area_mode || this.text_sel.is_some() || this.sel_drag.is_some()) {
                    this.area_mode = false;
                    this.text_sel = None;
                    this.sel_drag = None;
                    this.palette_open = false;
                    cx.notify();
                    return;
                }
                // ⌘C: copy the selected text (or box-extracted text).
                #[cfg(feature = "markup")]
                if secondary
                    && key == "c"
                    && let Some(sel) = this.text_sel
                    && let Some(text) = this.extract_selected_text(sel)
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    return;
                }
                match key {
                    "pagedown" => this.next_page(cx),
                    "pageup" => this.prev_page(cx),
                    "home" => this.go_to_page(0, cx),
                    "end" => {
                        let last = this.dims.len().saturating_sub(1);
                        this.go_to_page(last, cx);
                    }
                    "=" | "+" if secondary => this.zoom_in(cx),
                    "-" if secondary => this.zoom_out(cx),
                    "0" if secondary => this.reset_zoom(cx),
                    _ => {}
                }
            }));

        // Right-button pan + left-button text/box selection drag handlers.
        let root = root
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _window, cx| {
                if let Some((start_pos, start_offset)) = this.pan_drag {
                    let dx = f32::from(ev.position.x - start_pos.x);
                    let dy = f32::from(ev.position.y - start_pos.y);
                    let max = this.scroll.max_offset();
                    let next_x = (f32::from(start_offset.x) + dx)
                        .clamp(-f32::from(max.x).max(0.0), 0.0);
                    let next_y = (f32::from(start_offset.y) + dy)
                        .clamp(-f32::from(max.y).max(0.0), 0.0);
                    this.scroll.set_offset(point(px(next_x), px(next_y)));
                    cx.notify();
                    return;
                }
                #[cfg(feature = "markup")]
                {
                    let Some(mut drag) = this.sel_drag else {
                        return;
                    };
                    if let Some(n) = this.point_to_page_clamped(ev.position, drag.page) {
                        drag.current_pt = n;
                        drag.current_screen = ev.position;
                        if !this.box_drag
                            && let Some(TextSlot::Ready(pt)) = this.page_text.get(&drag.page)
                        {
                            if drag.anchor_run.is_none()
                                && let Some(anchor) = pt.resolve_caret(drag.start_pt, None, None)
                            {
                                drag.anchor_run = Some(anchor.run_index);
                                drag.preferred_block = Some(anchor.block_id);
                                drag.previous_line = Some(anchor.line_id);
                            }
                            if let Some(focus) =
                                pt.resolve_caret(n, drag.preferred_block, drag.previous_line)
                            {
                                drag.focus_run = Some(focus.run_index);
                                drag.preferred_block = Some(focus.block_id);
                                drag.previous_line = Some(focus.line_id);
                            }
                        }
                        this.sel_drag = Some(drag);
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _ev, _window, cx| {
                    if this.pan_drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Right,
                cx.listener(|this, _ev, _window, cx| {
                    if this.pan_drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.scrollbar_drag = None;
                    this.thumbnail_scrollbar_drag = None;
                    this.toc_scrollbar_drag = None;
                    this.toc_drag = None;
                    #[cfg(feature = "markup")]
                    {
                        let Some(drag) = this.sel_drag.take() else {
                            return;
                        };
                        let dx = f32::from(drag.current_screen.x - drag.start_screen.x);
                        let dy = f32::from(drag.current_screen.y - drag.start_screen.y);
                        if dx.hypot(dy) < 3.0 {
                            cx.notify();
                            return;
                        }
                        this.area_mode = false;
                        this.text_sel = Some(TextSelection {
                            page: drag.page,
                            start_pt: drag.start_pt,
                            end_pt: drag.current_pt,
                            is_box: this.box_drag,
                            run_range: drag.anchor_run.zip(drag.focus_run),
                        });
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.scrollbar_drag = None;
                    this.thumbnail_scrollbar_drag = None;
                    this.toc_scrollbar_drag = None;
                    this.toc_drag = None;
                    #[cfg(feature = "markup")]
                    if let Some(drag) = this.sel_drag.take() {
                        let dx = f32::from(drag.current_screen.x - drag.start_screen.x);
                        let dy = f32::from(drag.current_screen.y - drag.start_screen.y);
                        if dx.hypot(dy) >= 3.0 {
                            this.area_mode = false;
                            this.text_sel = Some(TextSelection {
                                page: drag.page,
                                start_pt: drag.start_pt,
                                end_pt: drag.current_pt,
                                is_box: this.box_drag,
                                run_range: drag.anchor_run.zip(drag.focus_run),
                            });
                        }
                        cx.notify();
                    }
                }),
            );

        // Find bar overlay (search): a floating bar with the query, match count, and
        // prev/next/close. Deferred so it paints over the page area below the header.
        #[cfg(feature = "search")]
        let root = if self.search_open {
            let count = if self.search_query.trim().is_empty() {
                // Empty query: the field already shows the "Find…" placeholder, so the
                // count reads "0 / 0" rather than repeating it.
                "0 / 0".to_string()
            } else if self
                .page_text
                .values()
                .any(|s| matches!(s, TextSlot::Loading))
            {
                "searching…".to_string()
            } else if self.matches.is_empty() {
                "no results".to_string()
            } else {
                format!(
                    "{} / {}",
                    self.current_match.map_or(0, |i| i + 1),
                    self.matches.len()
                )
            };
            let field = div()
                .w(px(160.0))
                .min_w(px(80.0))
                .h(px(20.0))
                .flex()
                .flex_row()
                .items_center()
                .text_color(style.header_fg)
                .child(Input::new(&self.search_input).xsmall().h(px(20.0)).text_size(px(12.0)));
            root.child(deferred(
                div()
                    .absolute()
                    .top(px(14.0))
                    .right(px(16.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(style.card_border)
                    .bg(style.surface)
                    .shadow(style.popover_shadow())
                    .text_size(px(12.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(field)
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        if ev.keystroke.key == "escape" {
                            this.close_search(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        div()
                            .px(px(2.0))
                            .text_size(px(11.0))
                            .text_color(style.header_muted)
                            .child(count),
                    )
                    .child(div().w(px(1.0)).h(px(14.0)).bg(style.divider))
                    .child(
                        self.icon_control("pdf-find-prev", IconName::ChevronLeft, false)
                            .size(px(22.0))
                            .on_click(cx.listener(|this, _, _w, cx| this.prev_match(cx)))
                            .tooltip(self.tip("Previous match (⇧⏎ / ⌘⇧G)")),
                    )
                    .child(
                        self.icon_control("pdf-find-next", IconName::ChevronRight, false)
                            .size(px(22.0))
                            .on_click(cx.listener(|this, _, _w, cx| this.next_match(cx)))
                            .tooltip(self.tip("Next match (⏎ / ⌘G)")),
                    )
                    .child(
                        self.icon_control("pdf-find-close", IconName::Close, false)
                            .size(px(22.0))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_search(window, cx)),
                            )
                            .tooltip(self.tip("Close (Esc)")),
                    ),
            ))
        } else {
            root
        };

        // Custom overlay scrollbar: a draggable thumb floating over the viewport's
        // right edge. `None` when the whole document fits (or before first layout), so
        // it only appears when there's something to scroll. The track is transparent
        // and event-transparent (no id/handlers) — only the thumb is grabbable.
        let scrollbar = self.scrollbar_metrics().map(|m| {
            let dragging = self.scrollbar_drag.is_some();
            let thumb_bg = Hsla {
                a: 0.45,
                ..style.header_muted
            };
            let thumb_hover = Hsla {
                a: 0.75,
                ..style.header_muted
            };
            div()
                .absolute()
                .top_0()
                .right_0()
                .w(px(16.0))
                .h(px(m.track_h))
                .group("pdf-scrollbar-track")
                .child(
                    div()
                        .id("pdf-scrollbar-thumb")
                        .absolute()
                        .top(px(m.thumb_top))
                        .right(px(2.0))
                        .w(px(SCROLLBAR_W - 4.0))
                        .h(px(m.thumb_h))
                        .rounded(px((SCROLLBAR_W - 4.0) / 2.0))
                        .bg(thumb_bg)
                        .when(!dragging, |s| {
                            s.opacity(0.)
                                .group_hover("pdf-scrollbar-track", |h| h.opacity(1.))
                        })
                        .hover(|h| h.bg(thumb_hover))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                // Remember where on the thumb we grabbed so it tracks the
                                // cursor without jumping; stop propagation so the viewer's
                                // root mouse-down doesn't also start a highlight selection.
                                if let Some(m) = this.scrollbar_metrics() {
                                    window.focus(&this.focus, cx);
                                    this.scrollbar_drag =
                                        Some(f32::from(ev.position.y) - m.track_top - m.thumb_top);
                                }
                                cx.stop_propagation();
                            }),
                        )
                        // `on_drag` + `on_drag_move` (not a bounds-gated root
                        // `on_mouse_move`) so the thumb keeps following the cursor even
                        // when it leaves the element — or the window — mid-drag.
                        .on_drag(ScrollbarDrag, |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.new(|_| ScrollbarDrag)
                        })
                        .on_drag_move(cx.listener(
                            |this, e: &gpui::DragMoveEvent<ScrollbarDrag>, _window, cx| {
                                let Some(grab) = this.scrollbar_drag else {
                                    return;
                                };
                                let Some(m) = this.scrollbar_metrics() else {
                                    return;
                                };
                                if m.thumb_max_travel <= 0.0 {
                                    return;
                                }
                                let pointer = f32::from(e.event.position.y);
                                let thumb_top =
                                    (pointer - m.track_top - grab).clamp(0.0, m.thumb_max_travel);
                                let scroll_y = thumb_top / m.thumb_max_travel * m.max_scroll;
                                let cur_x = this.scroll.offset().x;
                                this.scroll.set_offset(point(cur_x, px(-scroll_y)));
                                cx.notify();
                            },
                        )),
                )
        });

        // Floating jump buttons above the bottom-right capsule: "scroll to top"
        // (shown past half a viewport from top) and "scroll to bottom" (shown
        // when more than half a viewport remains below).
        let scroll_jump_btns = {
            let viewport_h = f32::from(self.scroll.bounds().size.height);
            let scroll_y = f32::from(-self.scroll.offset().y).max(0.0);
            let max_scroll = self
                .scrollbar_metrics()
                .map(|m| m.max_scroll)
                .unwrap_or_else(|| f32::from(self.scroll.max_offset().y).max(0.0));
            let show_top = viewport_h > 1.0 && scroll_y > viewport_h * 0.5;
            let show_bottom = viewport_h > 1.0 && max_scroll - scroll_y > viewport_h * 0.5;

            let make_jump_btn =
                |id: &'static str, icon: IconName, tip_text: &'static str| {
                    div()
                        .id(id)
                        .size(px(32.0))
                        .rounded(px(16.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(style.surface)
                        .text_color(style.header_fg)
                        .border_1()
                        .border_color(style.card_border)
                        .shadow(style.popover_shadow())
                        .cursor_pointer()
                        .hover(|s| s.bg(style.hover))
                        .child(Icon::new(icon).size(px(15.0)))
                        .tooltip(self.tip(tip_text))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                };

            (show_top || show_bottom).then(|| {
                div()
                    .id("pdf-scroll-jump-controls")
                    .absolute()
                    .bottom(px(56.0))
                    .right(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .children(show_top.then(|| {
                        make_jump_btn("pdf-scroll-top", IconName::ChevronUp, "回到顶部 (Home)")
                            .on_click(cx.listener(|this, _, _window, cx| this.go_to_page(0, cx)))
                    }))
                    .children(show_bottom.then(|| {
                        make_jump_btn("pdf-scroll-bottom", IconName::ChevronDown, "直达底部")
                            .on_click(cx.listener(|this, _, _window, cx| this.scroll_to_bottom(cx)))
                    }))
            })
        };

        // Unified left-hand navigation panel with 3-tab icon bar ("全部页面" / "书签" / "文档大纲")
        // and a shared-element sliding bottom indicator matching Folio's tab/project bars.
        let outline_mode = self.effective_outline_mode();
        let has_outline = self.has_outline();
        let outline_panel = outline_rendered.then(|| {
            let body: gpui::AnyElement = match outline_mode {
                OutlineMode::Directory => {
                    if !has_outline {
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(8.0))
                            .px(px(16.0))
                            .text_color(style.header_muted)
                            .child(Icon::new(IconName::ListTree).size(px(22.0)).opacity(0.45))
                            .child(div().text_size(px(12.0)).child("当前文档无目录"))
                            .into_any_element()
                    } else {
                        let tree = build_outline_tree(&self.outline);
                        let active_index = self
                            .outline
                            .iter()
                            .enumerate()
                            .rfind(|(_, item)| item.page.is_some_and(|p| p <= current))
                            .map(|(i, _)| i);
                        let nodes = self.render_outline_nodes(&tree, 0, active_index, style, cx);
                        let toc_scrollbar = self.render_overlay_scrollbar(
                            "pdf-toc-scrollbar-thumb",
                            &style,
                            TocScrollbarDrag,
                            self.toc_scroll.clone(),
                            |this| this.toc_scrollbar_drag,
                            |this, v| this.toc_scrollbar_drag = v,
                            None,
                            cx,
                        );
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .id("pdf-toc")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.toc_scroll)
                                    .on_scroll(cx.listener(|_this, _event, _window, cx| {
                                        cx.notify();
                                    }))
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .children(nodes),
                            )
                            .children(toc_scrollbar)
                            .into_any_element()
                    }
                }
                OutlineMode::Thumbnails => {
                    let rows = (0..total)
                        .map(|index| self.render_thumbnail_card("pdf-thumb", index, current, style, cx))
                        .collect::<Vec<_>>();
                    let thumbnail_scrollbar = self.render_overlay_scrollbar(
                        "pdf-thumbnail-scrollbar-thumb",
                        &style,
                        ThumbnailScrollbarDrag,
                        self.thumbnail_scroll.clone(),
                        |this| this.thumbnail_scrollbar_drag,
                        |this, v| this.thumbnail_scrollbar_drag = v,
                        Some(|this, cx| this.ensure_thumbnails(cx)),
                        cx,
                    );
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("pdf-thumbnail-scroll")
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.thumbnail_scroll)
                                .px(px(8.0))
                                .py(px(8.0))
                                .on_scroll(cx.listener(|this, _event, _window, cx| {
                                    this.ensure_thumbnails(cx);
                                    cx.notify();
                                }))
                                .children(rows),
                        )
                        .children(thumbnail_scrollbar)
                        .into_any_element()
                }
                OutlineMode::Bookmarks => {
                    let bookmarked_pages: Vec<usize> = self
                        .bookmarks
                        .iter()
                        .copied()
                        .filter(|&page| page < total)
                        .collect();
                    if bookmarked_pages.is_empty() {
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(8.0))
                            .px(px(16.0))
                            .text_color(style.header_muted)
                            .child(Icon::new(IconName::Bookmark).size(px(22.0)).opacity(0.45))
                            .child(div().text_size(px(12.0)).child("暂无书签"))
                            .into_any_element()
                    } else {
                        let rows = bookmarked_pages
                            .into_iter()
                            .map(|index| {
                                self.render_thumbnail_card("pdf-bm", index, current, style, cx)
                            })
                            .collect::<Vec<_>>();
                        let bookmark_scrollbar = self.render_overlay_scrollbar(
                            "pdf-bookmark-scrollbar-thumb",
                            &style,
                            ThumbnailScrollbarDrag,
                            self.bookmark_scroll.clone(),
                            |this| this.bookmark_scrollbar_drag,
                            |this, v| this.bookmark_scrollbar_drag = v,
                            Some(|this, cx| this.ensure_thumbnails(cx)),
                            cx,
                        );
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .id("pdf-bookmark-scroll")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.bookmark_scroll)
                                    .px(px(8.0))
                                    .py(px(8.0))
                                    .on_scroll(cx.listener(|this, _event, _window, cx| {
                                        this.ensure_thumbnails(cx);
                                        cx.notify();
                                    }))
                                    .children(rows),
                            )
                            .children(bookmark_scrollbar)
                            .into_any_element()
                    }
                }
            };

            let tab_selection = self.outline_tab_selection.clone();
            let indicator_layer = tab_selection
                .layer(outline_mode, style.accent)
                .radius(px(1.5))
                .map_bounds(|raw, row| {
                    let bar_w = (f32::from(raw.size.width) * 0.46).clamp(24.0, 36.0);
                    let bar_h = 2.5_f32;
                    let local_x = f32::from(raw.origin.x)
                        + (f32::from(raw.size.width) - bar_w) * 0.5;
                    let local_y = (f32::from(row.size.height) - bar_h).max(0.0);
                    Bounds::new(
                        point(px(local_x), px(local_y)),
                        size(px(bar_w), px(bar_h)),
                    )
                });

            let make_tab = |id: &'static str,
                            icon: IconName,
                            mode: OutlineMode,
                            tip_text: &'static str,
                            cx: &mut Context<Self>| {
                let active = outline_mode == mode;
                let tab_selection = tab_selection.clone();
                div()
                    .id(id)
                    .relative()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(if active {
                        style.accent
                    } else {
                        style.header_muted
                    })
                    .hover(move |s| {
                        s.text_color(if active {
                            style.accent
                        } else {
                            style.header_fg
                        })
                    })
                    .when(active, |tab| {
                        tab.child(tab_selection.marker())
                    })
                    .child(Icon::new(icon).size(px(16.0)))
                    .tooltip(self.tip(tip_text))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.set_outline_mode(mode, cx);
                    }))
            };

            let header = div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(36.0))
                        .px(px(14.0))
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(style.header_fg)
                                .child("全部页面"),
                        ),
                )
                .child(
                    div()
                        .relative()
                        .h(px(34.0))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .border_b_1()
                        .border_color(style.divider)
                        .child(make_tab(
                            "pdf-outline-view-thumbs",
                            IconName::LayoutGrid,
                            OutlineMode::Thumbnails,
                            "全部页面",
                            cx,
                        ))
                        .child(make_tab(
                            "pdf-outline-view-bookmarks",
                            IconName::Bookmark,
                            OutlineMode::Bookmarks,
                            "书签",
                            cx,
                        ))
                        .child(make_tab(
                            "pdf-outline-view-dir",
                            IconName::ListTree,
                            OutlineMode::Directory,
                            "文档大纲",
                            cx,
                        ))
                        .child(indicator_layer),
                );

            let panel_w = self.toc_width;
            let inner_panel = div()
                .id("pdf-outline-panel")
                .relative()
                .flex_shrink_0()
                .w(px(panel_w))
                .h_full()
                .flex()
                .flex_col()
                .bg(style.bg)
                .border_r_1()
                .border_color(style.divider)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(header)
                .child(body);

            div()
                .relative()
                .w(px(panel_w * outline_progress))
                .h_full()
                .flex_shrink_0()
                .overflow_hidden()
                .child(
                    div()
                        .relative()
                        .w(px(panel_w))
                        .h_full()
                        .left(px(-panel_w * (1.0 - outline_progress)))
                        .opacity(0.6 + 0.4 * outline_progress)
                        .child(inner_panel),
                )
        });

        let outline_resize_handle = (self.outline_open && outline_progress >= 0.999).then(|| {
            div()
                .id("pdf-toc-resize")
                .w(px(5.0))
                .ml(px(-3.0))
                .flex_shrink_0()
                .h_full()
                .cursor_col_resize()
                .hover(|s| s.bg(style.hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &MouseDownEvent, _window, cx| {
                        this.toc_drag = Some((f32::from(ev.position.x), this.toc_width));
                        cx.stop_propagation();
                    }),
                )
                .on_drag(TocResizeDrag, |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.new(|_| TocResizeDrag)
                })
                .on_drag_move(cx.listener(
                    |this, e: &gpui::DragMoveEvent<TocResizeDrag>, _window, cx| {
                        if let Some((start_x, start_w)) = this.toc_drag {
                            let delta = f32::from(e.event.position.x) - start_x;
                            this.toc_width = (start_w + delta).clamp(168.0, 420.0);
                            this.outline_tab_selection.reset();
                            cx.notify();
                        }
                    },
                ))
        });

        let pan_cursor_veil = self.pan_drag.is_some().then(|| {
            div()
                .absolute()
                .inset_0()
                .cursor(gpui::CursorStyle::ClosedHand)
        });

        let scroll = self.scroll.clone();
        let rendered_viewport = (scroll.offset(), scroll.bounds().size);
        let view = cx.weak_entity();
        let stage = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .bg(style.canvas_bg)
            .when(self.pan_drag.is_some(), |s| s.cursor(gpui::CursorStyle::ClosedHand))
            .child(
                div()
                    .id("pdf-scroll")
                    .size_full()
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .when(self.pan_drag.is_some(), |s| s.cursor(gpui::CursorStyle::ClosedHand))
                    // The page column lives directly on the scroll element
                    // (not nested) so each page is a tracked scroll item —
                    // `point_to_page` reads real bounds via `bounds_for_item`.
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(PAGE_GAP))
                    .py(px(PAGE_PAD_Y))
                    // Scrolling doesn't re-run render on its own; notify so
                    // the next frame re-runs `ensure_window` + page counter.
                    .on_scroll(cx.listener(
                        |this, ev: &gpui::ScrollEvent, _window, cx| {
                            if ev.modifiers.control {
                                let delta = f32::from(ev.delta.pixel_delta(px(20.0)).y);
                                this.set_zoom(
                                    // GPUI reports upward wheel motion as positive.
                                    this.zoom * (delta * 0.001).exp(),
                                    cx,
                                );
                                cx.stop_propagation();
                            } else {
                                cx.notify();
                            }
                        },
                    ))
                    .children(slots),
            )
            .child(
                gpui::canvas(
                    move |_, window, _| {
                        // The scroll element commits item jumps and clamps its
                        // offset in prepaint, after render chose the page window.
                        if (scroll.offset(), scroll.bounds().size) != rendered_viewport {
                            window.on_next_frame(move |_, cx| {
                                let _ = view.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(scrollbar)
            .children(scroll_jump_btns)
            .child(bottom_right_capsule)
            .children(pan_cursor_veil);

        root.children(outline_panel)
            .children(outline_resize_handle)
            .child(stage)
            .into_any_element()
    }
}

/// The terminal-failure pane: the file name stays in the tab; the pane says
/// why the viewer is empty (instead of an eternal "Loading PDF…").
fn load_failed(
    style: PdfStyle,
    err: SharedString,
    open_external: Option<OpenExternalFn>,
) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .gap(px(6.))
        .items_center()
        .justify_center()
        .bg(style.bg)
        .child(
            div()
                .text_color(style.placeholder_fg)
                .child("This PDF couldn’t be opened"),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(style.placeholder_fg)
                .max_w(px(520.))
                .child(err),
        )
        // Graceful hand-off: the file may still open fine in the OS viewer
        // (unsupported encryption handler, exotic features).
        .children(open_external.map(|handler| {
            div()
                .id("pdf-open-external")
                .mt(px(8.))
                .px(px(10.))
                .py(px(4.))
                .rounded(px(5.))
                .border_1()
                .border_color(style.border)
                .text_size(px(12.))
                .text_color(style.header_fg)
                .cursor_pointer()
                .hover(|s| s.bg(style.placeholder_bg))
                .child("Open in system viewer")
                .on_click(move |_, window, cx| handler(window, cx))
        }))
}

fn loading(style: PdfStyle) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(style.bg)
        .child(div().text_color(style.placeholder_fg).child("Loading PDF…"))
}

/// A minimal themed tooltip view — gpui's `.tooltip()` takes any view, and we don't
/// pull in a UI crate just for one label.
struct Tip {
    text: SharedString,
    fg: Hsla,
    bg: Hsla,
    border: Hsla,
    shadow: Vec<BoxShadow>,
}

impl Render for Tip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().pt(px(22.0)).child(
            div()
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(self.border)
                .bg(self.bg)
                .shadow(self.shadow.clone())
                .text_color(self.fg)
                .text_size(px(11.5))
                .child(self.text.clone()),
        )
    }
}

/// Mac shortcut glyphs (`⇧⌘X`) as this platform writes them (`Ctrl+Shift+X`);
/// unchanged on macOS. Rewrites every shortcut inside `s`, so whole tooltips
/// like "Zoom in (⌘+)" pass through.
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
        assert_eq!(current_page(&dims, PAGE_WIDTH, 0.0), 0);
        // Page tops ≈ 16, 1087, 2158; scrolled to 2200 sits in page 2.
        assert_eq!(current_page(&dims, PAGE_WIDTH, 2200.0), 2);
    }

    #[test]
    fn page_top_y_accumulates() {
        let dims = letter_pages(10);
        assert_eq!(page_top_y(&dims, PAGE_WIDTH, 0), PAGE_PAD_Y);
        // page 1 top = pad + one page height + gap.
        let expected = PAGE_PAD_Y + display_height((8.5, 11.0), PAGE_WIDTH) + PAGE_GAP;
        assert!((page_top_y(&dims, PAGE_WIDTH, 1) - expected).abs() < 0.01);
    }

    #[test]
    fn zoom_widens_layout() {
        let dims = letter_pages(3);
        // A wider column pushes later pages further down.
        let one = page_top_y(&dims, PAGE_WIDTH, 2);
        let two = page_top_y(&dims, PAGE_WIDTH * 2.0, 2);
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
}
