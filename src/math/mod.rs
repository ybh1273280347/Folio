//! Shared in-process math layout worker and native GPUI formula glyph rendering.
pub(crate) mod layout;

pub(crate) use layout::register_font;
use layout::MathLayout;

use crate::theme::color as rgb;
use crate::model::{AppSettings, MathFont};
use folio_ui::StickyId;
use gpui_kit::{
    base::ScrollableMask,
    component::text::{
        InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
    },
    prelude::FluentBuilder as _,
    *,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    task::{Context as TaskContext, Poll, Waker},
    thread,
    time::Duration,
};

#[derive(Default)]
struct ReadySignalState {
    notified: bool,
    closed: bool,
    waker: Option<Waker>,
}

struct ReadySignal {
    state: Mutex<ReadySignalState>,
}

impl ReadySignal {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ReadySignalState::default()),
        })
    }

    fn notify(&self) {
        let waker = {
            let mut state = self.state.lock().expect("math signal lock");
            state.notified = true;
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn close(&self) {
        let waker = {
            let mut state = self.state.lock().expect("math signal lock");
            state.closed = true;
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn wait(self: &Arc<Self>) -> WaitReady {
        WaitReady {
            signal: Arc::clone(self),
        }
    }
}

struct WaitReady {
    signal: Arc<ReadySignal>,
}

impl Future for WaitReady {
    type Output = bool;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let mut state = self.signal.state.lock().expect("math signal lock");
        if state.notified {
            state.notified = false;
            return Poll::Ready(true);
        }
        if state.closed {
            return Poll::Ready(false);
        }
        state.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

#[derive(Clone)]
enum Formula {
    Ready(Arc<MathLayout>),
    Failed(String),
}
#[derive(Clone)]
struct MathContent {
    id: u64,
    latex: String,
    display: bool,
}
pub enum MathPreview {
    Empty,
    Ready(Arc<MathLayout>),
    Stale(Arc<MathLayout>),
    Pending,
    Failed,
}
pub enum MathReady {
    Ready,
    Edit {
        id: u64,
        latex: String,
        display: bool,
    },
}
static NEXT_FORMULA: AtomicU64 = AtomicU64::new(1);
static FORMULA_ACCESS_TICK: AtomicU64 = AtomicU64::new(1);
const MAX_CACHED_FORMULAS: usize = 512;
const DEFAULT_CJK_FONT: &str = "Microsoft YaHei";

#[derive(Clone)]
struct CachedFormula {
    formula: Formula,
    last_used: u64,
}

fn next_access_tick() -> u64 {
    FORMULA_ACCESS_TICK.fetch_add(1, Ordering::Relaxed)
}

#[derive(Default)]
struct FormulaCache {
    assets: HashMap<[u8; 32], CachedFormula>,
    pending: HashSet<[u8; 32]>,
    exports: usize,
    revision: u64,
}

impl FormulaCache {
    fn trim(&mut self) {
        // Full-document capture must see every layout in a single pass.
        if self.exports != 0 || self.assets.len() <= MAX_CACHED_FORMULAS {
            return;
        }
        let remove_count = self.assets.len() - (MAX_CACHED_FORMULAS * 3 / 4);
        let mut order: Vec<_> = self.assets
            .iter()
            .map(|(&key, entry)| (entry.last_used, key))
            .collect();
        order.sort_unstable_by_key(|(tick, _)| *tick);
        for (_, key) in order.into_iter().take(remove_count) {
            self.assets.remove(&key);
        }
    }

    fn request(
        &mut self,
        requests: &mpsc::Sender<MathRequest>,
        latex: &str,
        display: bool,
        appearance: MathAppearance,
    ) -> Option<Formula> {
        let key = key(latex, display, appearance);
        if let Some(entry) = self.assets.get_mut(&key) {
            entry.last_used = next_access_tick();
            return Some(entry.formula.clone());
        }
        if self.pending.insert(key) {
            requests
                .send(MathRequest {
                    key,
                    latex: latex.to_owned(),
                    display,
                    font: appearance.font,
                    fallback_font: appearance.fallback_font,
                })
                .expect("math worker is alive");
        }
        None
    }
}

pub(crate) struct MathExport(Arc<Mutex<FormulaCache>>);

impl Drop for MathExport {
    fn drop(&mut self) {
        let mut cache = self.0.lock().expect("math cache lock");
        cache.exports -= 1;
        cache.trim();
    }
}

#[derive(Clone, Copy)]
pub(crate) enum MathDisplaySize {
    Markdown,
    Ai,
    MarkdownPreview,
}

#[derive(Clone, Copy, PartialEq)]
struct MathAppearance {
    font: MathFont,
    fallback_font: FontId,
    display_size: f32,
    ai_display_size: f32,
    inline_scale: f32,
}
struct MathRequest {
    key: [u8; 32],
    latex: String,
    display: bool,
    font: MathFont,
    fallback_font: FontId,
}

pub struct MathRenderer {
    cache: Arc<Mutex<FormulaCache>>,
    requests: mpsc::Sender<MathRequest>,
    appearance: Arc<Mutex<MathAppearance>>,
    _task: Task<()>,
}
impl EventEmitter<MathReady> for MathRenderer {}
impl MathRenderer {
    pub(crate) fn revision(&self) -> u64 {
        self.cache.lock().expect("math cache lock").revision
    }

    pub(crate) fn is_idle_at(&self, revision: u64) -> bool {
        let cache = self.cache.lock().expect("math cache lock");
        cache.pending.is_empty() && cache.revision == revision
    }

    pub(crate) fn begin_export(&self) -> MathExport {
        self.cache.lock().expect("math cache lock").exports += 1;
        MathExport(self.cache.clone())
    }

    pub fn new(cx: &mut Context<Self>) -> Self {
        let cache = Arc::new(Mutex::new(FormulaCache::default()));
        let results = cache.clone();
        let (requests, jobs) = mpsc::channel::<MathRequest>();
        let signal = ReadySignal::new();
        let worker_signal = Arc::clone(&signal);
        let text_system = cx.text_system().clone();
        thread::spawn(move || {
            let mut typesetter = layout::Typesetter::new(text_system);
            while let Ok(first) = jobs.recv() {
                for request in std::iter::once(first).chain(jobs.try_iter()) {
                    if !results.lock().expect("math cache lock").pending.contains(&request.key) {
                        continue;
                    }
                    let formula = match typesetter.typeset(
                        &request.latex,
                        request.display,
                        request.font,
                        request.fallback_font,
                    ) {
                        Ok(layout) => Formula::Ready(Arc::new(layout)),
                        Err(error) => Formula::Failed(error.to_string()),
                    };
                    let mut cache = results.lock().expect("math cache lock");
                    if cache.pending.remove(&request.key) {
                        cache.revision = cache.revision.wrapping_add(1);
                        cache.assets.insert(
                            request.key,
                            CachedFormula {
                                formula,
                                last_used: next_access_tick(),
                            },
                        );
                        cache.trim();
                        drop(cache);
                        worker_signal.notify();
                    }
                }
                typesetter.release_fallback_faces();
            }
            worker_signal.close();
        });
        let task = cx.spawn(async move |this, cx| {
            while signal.wait().await {
                // Coalesce bursts of completed formulas into a single UI repaint.
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                if this.update(cx, |_, cx| cx.emit(MathReady::Ready)).is_err() {
                    break;
                }
            }
        });
        Self {
            cache,
            requests,
            appearance: Arc::new(Mutex::new(MathAppearance {
                font: MathFont::default(),
                fallback_font: cx.text_system().resolve_font(&font(DEFAULT_CJK_FONT)),
                display_size: 23.8,
                ai_display_size: 23.8,
                inline_scale: 1.,
            })),
            _task: task,
        }
    }
    pub fn set_appearance(&self, settings: &AppSettings, cx: &mut Context<Self>) {
        layout::register_font(settings.math_font, cx);
        let fallback_family = if settings.cjk_fallback_font.is_empty() {
            DEFAULT_CJK_FONT
        } else {
            &settings.cjk_fallback_font
        };
        let updated = MathAppearance {
            font: settings.math_font,
            fallback_font: cx.text_system().resolve_font(&font(fallback_family.to_owned())),
            display_size: settings.markdown_font_size as f32 * settings.math_scale,
            ai_display_size: settings.ai_font_size as f32 * settings.math_scale,
            inline_scale: settings.inline_math_scale,
        };
        let previous = std::mem::replace(
            &mut *self.appearance.lock().expect("math appearance lock"),
            updated,
        );
        if previous.font != updated.font || previous.fallback_font != updated.fallback_font {
            // Release formulas cached under the old font; visible formulas re-enqueue on paint.
            let mut cache = self.cache.lock().expect("math cache lock");
            cache.pending.clear();
            cache.assets.clear();
        }
        if previous != updated {
            cx.emit(MathReady::Ready);
        }
    }
    pub fn cached_layout(&self, latex: &str, display: bool) -> Option<Arc<MathLayout>> {
        let appearance = *self.appearance.lock().expect("math appearance lock");
        let k = key(latex, display, appearance);
        let mut cache = self.cache.lock().expect("math cache lock");
        match cache.assets.get_mut(&k) {
            Some(entry) => {
                entry.last_used = next_access_tick();
                match &entry.formula {
                    Formula::Ready(layout) => Some(layout.clone()),
                    Formula::Failed(_) => None,
                }
            }
            None => None,
        }
    }
    pub fn preview_scale(&self, display: bool) -> f32 {
        let appearance = *self.appearance.lock().expect("math appearance lock");
        if display {
            appearance.display_size / 10.
        } else {
            (appearance.display_size * 0.85 * appearance.inline_scale).max(16.) / 10.
        }
    }
    /// Non-blocking live preview with Last-Good fallback: while a half-typed
    /// LaTeX expression does not yet parse, hold the previous valid layout at
    /// dimmed alpha (`Stale`) so the preview never flashes red or jumps height.
    pub fn preview(
        &self,
        latex: &str,
        display: bool,
        last_good: &mut Option<Arc<MathLayout>>,
    ) -> MathPreview {
        if latex.trim().is_empty() {
            *last_good = None;
            return MathPreview::Empty;
        }
        let appearance = *self.appearance.lock().expect("math appearance lock");
        let cached = self.cache.lock().expect("math cache lock")
            .request(&self.requests, latex, display, appearance);
        match cached {
            Some(Formula::Ready(layout)) => {
                *last_good = Some(layout.clone());
                MathPreview::Ready(layout)
            }
            Some(Formula::Failed(_)) => match last_good.clone() {
                Some(good) => MathPreview::Stale(good),
                None => MathPreview::Failed,
            },
            None => match last_good.clone() {
                Some(good) => MathPreview::Ready(good),
                None => MathPreview::Pending,
            },
        }
    }
    pub(crate) fn plugin(
        &self,
        display: bool,
        renderer: Entity<MathRenderer>,
        display_size: MathDisplaySize,
    ) -> MathPlugin {
        MathPlugin {
            cache: self.cache.clone(),
            requests: self.requests.clone(),
            appearance: self.appearance.clone(),
            display,
            display_size,
            renderer: renderer.downgrade(),
        }
    }
}
fn key(latex: &str, display: bool, appearance: MathAppearance) -> [u8; 32] {
    // In-memory only. Scale and theme are applied after typesetting.
    Sha256::new()
        .chain_update([appearance.font as u8, display as u8])
        .chain_update(appearance.fallback_font.0.to_le_bytes())
        .chain_update(latex.as_bytes())
        .finalize()
        .into()
}
#[derive(Clone)]
pub struct MathPlugin {
    cache: Arc<Mutex<FormulaCache>>,
    requests: mpsc::Sender<MathRequest>,
    appearance: Arc<Mutex<MathAppearance>>,
    display: bool,
    display_size: MathDisplaySize,
    renderer: WeakEntity<MathRenderer>,
}
impl MathPlugin {
    fn formula_element(
        &self,
        content: &MathContent,
        scale: f32,
        max_width: Option<Pixels>,
    ) -> (AnyElement, Option<Size<Pixels>>, f32) {
        let appearance = *self.appearance.lock().expect("math appearance lock");
        let formula = self.cache.lock().expect("math cache lock")
            .request(&self.requests, &content.latex, content.display, appearance);
        match formula {
            Some(Formula::Ready(layout)) => {
                let natural_width = (layout.width * scale).ceil() + 1.;
                let effective_scale = match max_width {
                    Some(limit) if natural_width > f32::from(limit) => {
                        let target = (f32::from(limit) - 2.).max(1.);
                        (target / layout.width.max(1.)).min(scale).max(0.05)
                    }
                    _ => scale,
                };
                let (width, height, baseline) = (
                    (layout.width * effective_scale).ceil() + 1.,
                    (layout.height * effective_scale).ceil() + 1.,
                    layout.baseline * effective_scale,
                );
                // Round the canvas up: layout rounding must not put the exact TeX
                // baseline outside its height and trigger GPUI's plain-text fallback.
                (
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            layout.paint(bounds.origin, effective_scale, window, cx)
                        },
                    )
                    .w(px(width))
                    .h(px(height))
                    .into_any_element(),
                    Some(size(px(width), px(height))),
                    baseline,
                )
            }
            Some(Formula::Failed(error)) => (
                div()
                    .when_some(max_width, |d, limit| d.max_w(limit).overflow_hidden())
                    .text_color(rgb(0xa16b60))
                    .child(crate::i18n::media::math_layout_failed(&content.latex, &error))
                    .into_any_element(),
                None,
                14.,
            ),
            None if content.display => {
                let est_h = estimate_display_math_height(&content.latex, scale * 10.);
                (
                    div()
                        .w_full()
                        .h(px(est_h))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(0x787774))
                        .child(crate::i18n::media::MATH_PENDING.get())
                        .into_any_element(),
                    None,
                    est_h * 0.5,
                )
            }
            None => (
                div()
                    .when_some(max_width, |d, limit| d.max_w(limit).overflow_hidden())
                    .text_color(rgb(0x787774))
                    .child(crate::i18n::media::MATH_PENDING.get())
                    .into_any_element(),
                None,
                14.,
            ),
        }
    }
    fn editable(&self, content: &MathContent, element: AnyElement) -> Div {
        let renderer = self.renderer.clone();
        let (id, latex, display) = (content.id, content.latex.clone(), content.display);
        div()
            .when(display, |d| d.w_full().min_w_0())
            .cursor_pointer()
            .child(element)
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                // A normal click belongs to the editor's selection/drag path.
                // Open LaTeX editing only on double-click, including inline math.
                if event.click_count != 2 || event.modifiers.shift {
                    return;
                }
                renderer
                    .update(cx, |_, cx| {
                        cx.emit(MathReady::Edit {
                            id,
                            latex: latex.clone(),
                            display,
                        })
                    })
                    .expect("formula renderer is alive");
                cx.stop_propagation();
            })
    }
}
impl MarkdownPlugin for MathPlugin {
    fn is_block(&self) -> bool {
        self.display
    }
    fn name(&self) -> &str {
        if self.display {
            "folio-display-math"
        } else {
            "folio-inline-math"
        }
    }
    fn parse(
        &self,
        node: &markdown::mdast::Node,
        context: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let latex = match node {
            markdown::mdast::Node::Math(math) if self.display => &math.value,
            markdown::mdast::Node::InlineMath(math) if !self.display => &math.value,
            _ => return None,
        };
        // Defer typesetting until a formula actually enters layout/render so
        // off-screen formulas in long documents incur zero layout work or cache cost.
        let canonical = math_source(node, context);
        Some(
            MarkdownNode::new(
                self.name().to_owned(),
                MathContent {
                    id: NEXT_FORMULA.fetch_add(1, Ordering::Relaxed),
                    latex: latex.clone(),
                    display: self.display,
                },
            )
            .text(canonical.clone())
            .markdown(canonical),
        )
    }
    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let content = node.data::<MathContent>().expect("math content");
        // Block plugins lack the inline text context, so each surface selects
        // its own body size while sharing the typeset formula and scale setting.
        let appearance = *self.appearance.lock().expect("math appearance lock");
        let size = match self.display_size {
            MathDisplaySize::Markdown => appearance.display_size,
            MathDisplaySize::Ai => appearance.ai_display_size,
            MathDisplaySize::MarkdownPreview => {
                appearance.display_size * crate::ui::MARKDOWN_PREVIEW_BODY_SCALE
            }
        };
        let (element, _, _) = self.formula_element(content, size / 10., None);
        if matches!(self.display_size, MathDisplaySize::Ai) {
            let start = node.source_range().expect("parsed math has a span").start as u64;
            return scrollable_display_formula(
                ("ai-formula", start),
                ("ai-formula-scroll", start),
                element,
                window,
                cx,
            );
        }
        if window.is_vector_capture() {
            return self
                .editable(
                    content,
                    div()
                        .flex()
                        .justify_center()
                        .py_2()
                        .child(element)
                        .into_any_element(),
                )
                .into_any_element();
        }
        let scrolled = scrollable_display_formula(
            ("md-formula", content.id),
            ("md-formula-scroll", content.id),
            element,
            window,
            cx,
        );
        self.editable(content, scrolled).into_any_element()
    }
    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _: &mut Window,
        _: &mut App,
    ) -> Option<InlineElement> {
        let content = node.data::<MathContent>().expect("math content").clone();
        let inline_scale = self
            .appearance
            .lock()
            .expect("math appearance lock")
            .inline_scale;
        let scale = f32::from(context.font_size()) * inline_scale / 10.;
        let plugin = self.clone();
        let fitted_content = content.clone();
        let highlight = context.text_style().background_color;
        let line_height = context.line_height();
        Some(
            inline_formula_element(self, &content, scale, None, highlight, line_height)
                .expect("natural inline element")
                .with_fit_to_width(move |max_width| {
                    inline_formula_element(
                        &plugin,
                        &fitted_content,
                        scale,
                        Some(max_width),
                        highlight,
                        line_height,
                    )
                }),
        )
    }
}

fn scrollable_display_formula(
    container_id: (&'static str, u64),
    scroll_key: (&'static str, u64),
    element: AnyElement,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let scroll = window
        .use_keyed_state(scroll_key, cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone();
    let sticky = folio_ui::current_sticky_viewport();
    let sticky_id = StickyId((1u64 << 63) | scroll_key.1);
    if let Some(sticky) = sticky.as_ref() {
        sticky.register_handle(sticky_id, scroll.clone());
    }
    let bounds_recorder = sticky.as_ref().map(|sticky| {
        let sticky = sticky.clone();
        canvas(
            move |bounds, _, _| sticky.set_bounds(sticky_id, bounds),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    });
    let local_scrollbar = if sticky.is_some() {
        None
    } else {
        Some(
            crate::ui::scrollbar_horizontal(&scroll)
                .id(("md-formula-scrollbar", scroll_key.1)),
        )
    };
    div()
        .id(container_id)
        .relative()
        .w_full()
        .child(
            div()
                .id("viewport")
                .w_full()
                .flex()
                .py_2()
                .overflow_hidden()
                .track_scroll(&scroll)
                // Auto margins center short formulas and leave the start
                // of an overflowing formula at the viewport's left edge.
                .child(div().mx_auto().flex_shrink_0().child(element)),
        )
        // Only horizontal gestures belong to the formula. Vertical wheel
        // events continue through to the document/conversation scroller.
        .child(ScrollableMask::new(Axis::Horizontal, &scroll))
        .children(bounds_recorder)
        .when_some(local_scrollbar, |view, bar| view.child(bar))
        .into_any_element()
}

fn inline_formula_element(
    plugin: &MathPlugin,
    content: &MathContent,
    scale: f32,
    max_width: Option<Pixels>,
    highlight: Option<gpui::Hsla>,
    line_height: Pixels,
) -> Option<InlineElement> {
    let (element, explicit_size, baseline) = plugin.formula_element(content, scale, max_width);
    if max_width.is_some() && explicit_size.is_none() {
        return None;
    }
    let formula = plugin
        .editable(content, element)
        .min_h(line_height)
        .when_some(highlight, |formula, color| formula.bg(color))
        .into_any_element();
    let mut inline = InlineElement::new(formula).with_baseline(px(baseline));
    if let Some(size) = explicit_size.filter(|_| max_width.is_some()) {
        inline = inline.with_size(size);
    }
    Some(inline)
}

pub fn formula_id(node: &MarkdownNode) -> Option<u64> {
    node.data::<MathContent>().map(|content| content.id)
}

fn math_source(node: &markdown::mdast::Node, context: &MarkdownParseContext<'_>) -> String {
    let raw = context.node_source(node).expect("parsed math has source");
    canonical_math_source(node, context.source(), raw)
}

fn canonical_math_source(node: &markdown::mdast::Node, full_source: &str, raw: &str) -> String {
    match node {
        markdown::mdast::Node::Math(math) => format!("$$\n{}\n$$", math.value),
        _ => {
            if !raw.contains('\n') {
                return raw.to_owned();
            }
            let Some(start) = node.position().map(|pos| pos.start.offset) else {
                return raw.to_owned();
            };
            let line_start = full_source[..start]
                .rfind('\n')
                .map_or(0, |ix| ix + 1);
            let continuation: String = full_source[line_start..start]
                .chars()
                .map(|ch| if ch == '>' { '>' } else { ' ' })
                .collect();
            raw.split('\n')
                .enumerate()
                .map(|(ix, line)| {
                    if ix == 0 || continuation.is_empty() {
                        line
                    } else if line.trim_end() == continuation.trim_end() {
                        ""
                    } else {
                        line.strip_prefix(&continuation).unwrap_or(line)
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
    }
}

fn estimate_display_math_height(latex: &str, display_size: f32) -> f32 {
    let display_size = display_size.clamp(14.0, 28.0);
    let rows = latex.matches("\\\\").count() + 1;
    let tall = latex.contains("\\frac")
        || latex.contains("\\dfrac")
        || latex.contains("\\sum")
        || latex.contains("\\int")
        || latex.contains("\\prod")
        || latex.contains("\\lim")
        || latex.contains("\\begin{");
    let base = (display_size * 2.4).clamp(44.0, 72.0)
        + if tall { display_size * 0.9 } else { 0.0 };
    (base + (rows.saturating_sub(1) as f32) * (display_size * 1.65)).clamp(44.0, 280.0)
}

#[cfg(test)]
mod tests {
    use super::{canonical_math_source, estimate_display_math_height};
    use markdown::mdast::Node;

    #[test]
    #[ignore = "release benchmark for repeated formula requests"]
    fn bench_formula_requests() {
        use super::*;
        use std::{hint::black_box, time::Instant};

        let appearance = MathAppearance {
            font: MathFont::default(),
            fallback_font: FontId(1),
            display_size: 24.,
            ai_display_size: 20.,
            inline_scale: 1.,
        };
        let (tx, rx) = mpsc::channel();
        let mut cache = FormulaCache::default();
        let inputs: Vec<_> = (0..128)
            .map(|i| format!(r"\sum_{{k=1}}^{{{i}}}\frac{{x_k^2}}{{1+x_k}}"))
            .collect();
        let measure = |label: &str, cache: &mut FormulaCache| {
            let mut times: Vec<_> = (0..301)
                .map(|_| {
                    let start = Instant::now();
                    inputs.iter().enumerate().for_each(|(i, tex)| {
                        black_box(cache.request(&tx, tex, i % 2 == 0, appearance));
                    });
                    start.elapsed()
                })
                .skip(1)
                .collect();
            times.sort_unstable();
            eprintln!("{label} / 128 requests: p50 {:?}, p95 {:?}", times[149], times[284]);
        };
        measure("pending", &mut cache);
        assert_eq!(rx.try_iter().count(), inputs.len());
        // Exercise the completed lookup without a platform font system.
        cache.pending.drain().for_each(|key| {
            cache.assets.insert(key, CachedFormula {
                last_used: 0,
                formula: Formula::Failed("invalid TeX".into()),
            });
        });
        measure("cached failure", &mut cache);
        let inline = &inputs[1];
        let scaled = MathAppearance { inline_scale: 1.5, ..appearance };
        assert!(matches!(
            cache.request(&tx, inline, false, scaled),
            Some(Formula::Failed(_))
        ));
        let latin = MathAppearance { font: MathFont::LatinModern, ..appearance };
        let fallback = MathAppearance { fallback_font: FontId(2), ..appearance };
        assert!(cache.request(&tx, inline, true, appearance).is_none());
        assert!(cache.request(&tx, inline, false, latin).is_none());
        assert!(cache.request(&tx, inline, false, fallback).is_none());
        assert_eq!(rx.try_iter().count(), 3);
    }

    #[test]
    fn display_math_placeholder_scales_with_rows_and_tall_ops() {
        let simple = estimate_display_math_height("a + b = c", 18.0);
        let frac = estimate_display_math_height("\\frac{a}{b} = \\sum_{i=1}^n x_i", 18.0);
        let multiline = estimate_display_math_height("a &= 1 \\\\ b &= 2 \\\\ c &= 3", 18.0);
        assert!(simple >= 44.0 && simple < frac);
        assert!(multiline > frac);
        assert!(multiline <= 280.0);
    }

    #[test]
    fn math_source_strips_enclosing_blockquote_prefixes() {
        let src = "> [!NOTE]+\n> $$\n> \\alpha = \\frac{n}{s \\cdot m}\n> $$\n> $a +\n> b$\n";
        let mut opts = markdown::ParseOptions::gfm();
        opts.constructs.math_flow = true;
        opts.constructs.math_text = true;
        let ast = markdown::to_mdast(src, &opts).unwrap();
        let Node::Root(root) = &ast else { panic!() };
        let Node::Blockquote(quote) = &root.children[0] else { panic!() };
        let math_node = quote.children.iter().find(|n| matches!(n, Node::Math(_))).unwrap();
        let math_pos = math_node.position().unwrap();
        assert_eq!(
            canonical_math_source(math_node, src, &src[math_pos.start.offset..math_pos.end.offset]),
            "$$\n\\alpha = \\frac{n}{s \\cdot m}\n$$"
        );
        let Node::Paragraph(para) = quote.children.last().unwrap() else { panic!() };
        let inline_node = para.children.iter().find(|n| matches!(n, Node::InlineMath(_))).unwrap();
        let inline_pos = inline_node.position().unwrap();
        assert_eq!(
            canonical_math_source(inline_node, src, &src[inline_pos.start.offset..inline_pos.end.offset]),
            "$a +\nb$"
        );
    }
}
