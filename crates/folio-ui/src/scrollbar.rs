//! Shared overlay scrollbar for Folio surfaces.
//!
//! The scrollbar never occupies layout space: it floats in a 16 px hit zone at
//! the edge of the scroll viewport and uses the active theme's ink/background
//! tokens. Wheel, keyboard, selection anchoring and focus stay owned by GPUI's
//! native scroll container; this element only paints the thumb and maps pointer
//! drags / track clicks back to the existing [`ScrollbarHandle`].

use std::{
    cell::RefCell,
    collections::HashMap,
    panic::Location,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    App, Bounds, ContentMask, Element, ElementId, GlobalElementId, HitboxBehavior, Hsla,
    InspectorElementId, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Position, ScrollEvent, ScrollHandle, Size, Style, Window, fill, point, px,
    relative, size,
};
use gpui_kit::base::ScrollbarHandle;

/// Visible thumb width at rest.
const THUMB_REST: f32 = 4.0;
/// Visible thumb width while hovered or dragged.
const THUMB_HOVER: f32 = 8.0;
/// Transparent interaction zone at the viewport edge.
const HIT_ZONE: f32 = 16.0;
/// Distance between the resting thumb and the viewport edge.
const EDGE_INSET: f32 = 3.0;
/// Distance between the thumb and the two ends of its track.
const TRACK_END_INSET: f32 = 3.0;
/// Minimum thumb length.
const MIN_THUMB: f32 = 32.0;
/// Maximum thumb length as a fraction of the track.
const MAX_THUMB_RATIO: f32 = 0.40;
/// Sticky horizontal bar gap above the viewport bottom.
const STICKY_BOTTOM_GAP: f32 = 2.0;
/// Inner channel reserved for menu / popover scrollbars.
const POPOVER_CHANNEL: f32 = 10.0;
/// Fade hold after the last scroll activity.
const IDLE_HOLD: Duration = Duration::from_millis(800);
/// Fade out duration.
const FADE_OUT: Duration = Duration::from_millis(200);
/// Fade in / state transition duration.
const STATE_TRANSITION: Duration = Duration::from_millis(150);
/// Smooth page animation duration.
const PAGE_DURATION: Duration = Duration::from_millis(260);
/// Fraction of the viewport scrolled by a track click.
const PAGE_FRACTION: f32 = 0.90;
/// Exponential thumb length easing rate.
const LEN_EASE_RATE: f32 = 14.0;

const ALPHA_REST: f32 = 0.35;
const ALPHA_HOVER: f32 = 0.50;
const ALPHA_DRAG: f32 = 0.60;
const TRACK_ALPHA: f32 = 0.06;

/// Folio scrollbar ink/background projection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarTheme {
    pub ink: Hsla,
    pub background: Hsla,
    /// Opaque thumb used while a sticky horizontal bar floats over content.
    pub solid: Hsla,
}

impl ScrollbarTheme {
    pub fn new(ink: Hsla, background: Hsla) -> Self {
        let dark = background.to_rgb().r + background.to_rgb().g + background.to_rgb().b < 1.5;
        let mix = if dark { 0.32 } else { 0.18 };
        let solid = background.blend(ink.opacity(mix));
        Self {
            ink,
            background,
            solid,
        }
    }

    pub fn from_base_theme(cx: &App) -> Self {
        let colors = gpui_kit::base::Theme::global(cx).tokens.colors;
        Self::new(colors.foreground, colors.background)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollbarAxis {
    Vertical,
    Horizontal,
}

impl ScrollbarAxis {
    fn is_vertical(self) -> bool {
        matches!(self, Self::Vertical)
    }

    fn is_horizontal(self) -> bool {
        matches!(self, Self::Horizontal)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScrollbarVariant {
    Standard,
    Popover,
}

/// Identifies a wide block registered with a [`StickyViewport`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StickyId(pub u64);

#[derive(Clone)]
pub struct ActiveSticky {
    pub id: StickyId,
    pub handle: ScrollHandle,
    pub block_bounds: Bounds<Pixels>,
    pub floating: bool,
    pub edge_y: Pixels,
    pub viewport_bounds: Bounds<Pixels>,
}

struct StickyState {
    viewport: ScrollHandle,
    handles: HashMap<StickyId, ScrollHandle>,
    bounds: HashMap<StickyId, Bounds<Pixels>>,
    exclusions: Vec<Bounds<Pixels>>,
    active: Option<ActiveSticky>,
    last_viewport_offset: Point<Pixels>,
    viewport_moved: bool,
}

/// Per-frame registry shared by a vertical scroll viewport and the wide blocks
/// rendered inside it. The active candidate is chosen after the viewport has
/// measured every block, so only one sticky horizontal bar is painted at a time.
#[derive(Clone)]
pub struct StickyViewport {
    inner: Rc<RefCell<StickyState>>,
}

impl StickyViewport {
    pub fn new(viewport: ScrollHandle) -> Self {
        let last_viewport_offset = viewport.offset();
        Self {
            inner: Rc::new(RefCell::new(StickyState {
                viewport,
                handles: HashMap::new(),
                bounds: HashMap::new(),
                exclusions: Vec::new(),
                active: None,
                last_viewport_offset,
                viewport_moved: false,
            })),
        }
    }

    pub fn viewport_handle(&self) -> ScrollHandle {
        self.inner.borrow().viewport.clone()
    }

    pub fn enter(&self) -> StickyViewportGuard {
        let previous = STICKY_CURRENT.with(|current| current.replace(Some(self.clone())));
        StickyViewportGuard { previous }
    }

    pub fn register_handle(&self, id: StickyId, handle: ScrollHandle) {
        self.inner.borrow_mut().handles.insert(id, handle);
    }

    /// Clears the candidates registered by the previous rendered frame before
    /// the editor registers the visible wide blocks again.
    pub fn clear_handles(&self) {
        self.inner.borrow_mut().handles.clear();
    }

    pub fn set_bounds(&self, id: StickyId, bounds: Bounds<Pixels>) {
        self.inner.borrow_mut().bounds.insert(id, bounds);
    }

    pub fn begin_frame(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.active = None;
        inner.exclusions.clear();
    }

    /// Keep the sticky scrollbar from claiming pointer interaction over host
    /// controls (for example a table's bottom `+` add-row pill or grips) that
    /// happen to sit in the bar's transparent hit zone.
    pub fn exclude(&self, bounds: Bounds<Pixels>) {
        self.inner.borrow_mut().exclusions.push(bounds);
    }

    fn is_excluded(&self, point: Point<Pixels>) -> bool {
        self.inner
            .borrow()
            .exclusions
            .iter()
            .any(|bounds| bounds.contains(&point))
    }

    /// Selects the visible wide block with the largest vertical intersection.
    /// `bounds_for` supplies geometry owned by the host (editor table maps);
    /// blocks that registered bounds through [`Self::set_bounds`] are resolved
    /// automatically.
    pub fn finish_frame(
        &self,
        mut bounds_for: impl FnMut(StickyId) -> Option<Bounds<Pixels>>,
    ) {
        let mut inner = self.inner.borrow_mut();
        let viewport_bounds = inner.viewport.bounds();
        if viewport_bounds.size.width <= px(0.) || viewport_bounds.size.height <= px(0.) {
            inner.active = None;
            return;
        }
        let viewport_offset = inner.viewport.offset();
        let mut candidates: Vec<(StickyId, ScrollHandle)> = inner
            .handles
            .iter()
            .map(|(&id, handle)| (id, handle.clone()))
            .collect();
        candidates.sort_by_key(|(id, _)| id.0);
        let mut best: Option<(f32, ActiveSticky)> = None;
        for (id, handle) in candidates {
            let Some(block_bounds) = bounds_for(id).or_else(|| inner.bounds.get(&id).copied())
            else {
                continue;
            };
            let visible_top = block_bounds.top().max(viewport_bounds.top());
            let visible_bottom = block_bounds.bottom().min(viewport_bounds.bottom());
            let visible_h = f32::from(visible_bottom - visible_top);
            if visible_h <= 0.0 {
                continue;
            }
            let content = handle.content_size();
            let block_viewport_w = block_bounds.size.width;
            if block_viewport_w <= px(0.) || content.width <= block_viewport_w + px(0.5) {
                continue;
            }
            let edge_y = viewport_bounds.bottom() - px(STICKY_BOTTOM_GAP);
            let floating = block_bounds.bottom() > edge_y;
            let anchor_edge = if floating {
                viewport_bounds.bottom()
            } else {
                block_bounds.bottom()
            };
            let candidate = ActiveSticky {
                id,
                handle,
                block_bounds,
                floating,
                edge_y: anchor_edge,
                viewport_bounds,
            };
            if best
                .as_ref()
                .is_none_or(|(best_h, _)| visible_h > *best_h + 0.5)
            {
                best = Some((visible_h, candidate));
            }
        }
        inner.active = best.map(|(_, candidate)| candidate);
        if viewport_offset != inner.last_viewport_offset {
            inner.last_viewport_offset = viewport_offset;
            inner.viewport_moved = true;
        }
    }

    pub fn active(&self) -> Option<ActiveSticky> {
        self.inner.borrow().active.clone()
    }

    fn take_viewport_moved(&self) -> bool {
        std::mem::take(&mut self.inner.borrow_mut().viewport_moved)
    }
}

thread_local! {
    static STICKY_CURRENT: RefCell<Option<StickyViewport>> = const { RefCell::new(None) };
}

pub fn current_sticky_viewport() -> Option<StickyViewport> {
    STICKY_CURRENT.with(|current| current.borrow().clone())
}

pub struct StickyViewportGuard {
    previous: Option<StickyViewport>,
}

impl Drop for StickyViewportGuard {
    fn drop(&mut self) {
        STICKY_CURRENT.with(|current| {
            current.replace(self.previous.take());
        });
    }
}

/// Shared overlay scrollbar builder.
pub struct Scrollbar {
    id: ElementId,
    axis: ScrollbarAxis,
    handle: Option<Rc<dyn ScrollbarHandle>>,
    sticky: Option<StickyViewport>,
    viewport_bounds: Option<Bounds<Pixels>>,
    use_layout_bounds: bool,
    always_visible: bool,
    theme: Option<ScrollbarTheme>,
    variant: ScrollbarVariant,
}

impl Scrollbar {
    #[track_caller]
    pub fn new(handle: &ScrollHandle) -> Self {
        Self::with_handle(Rc::new(handle.clone()))
    }

    #[track_caller]
    pub fn with_handle(handle: Rc<dyn ScrollbarHandle>) -> Self {
        Self {
            id: ElementId::CodeLocation(*Location::caller()),
            axis: ScrollbarAxis::Vertical,
            handle: Some(handle),
            sticky: None,
            viewport_bounds: None,
            use_layout_bounds: false,
            always_visible: false,
            theme: None,
            variant: ScrollbarVariant::Standard,
        }
    }

    #[track_caller]
    pub fn vertical(handle: &ScrollHandle) -> Self {
        Self::new(handle).axis(ScrollbarAxis::Vertical)
    }

    #[track_caller]
    pub fn horizontal(handle: &ScrollHandle) -> Self {
        Self::new(handle).axis(ScrollbarAxis::Horizontal)
    }

    #[track_caller]
    pub fn horizontal_handle(handle: Rc<dyn ScrollbarHandle>) -> Self {
        Self::with_handle(handle).axis(ScrollbarAxis::Horizontal)
    }

    /// A single overlay horizontal bar driven by a [`StickyViewport`]'s active
    /// wide block. Render it after the scroll content inside a relative parent.
    #[track_caller]
    pub fn sticky_horizontal(sticky: &StickyViewport) -> Self {
        Self {
            id: ElementId::CodeLocation(*Location::caller()),
            axis: ScrollbarAxis::Horizontal,
            handle: None,
            sticky: Some(sticky.clone()),
            viewport_bounds: None,
            use_layout_bounds: false,
            always_visible: false,
            theme: None,
            variant: ScrollbarVariant::Standard,
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = id.into();
        self
    }

    pub fn axis(mut self, axis: ScrollbarAxis) -> Self {
        self.axis = axis;
        self
    }

    pub fn theme(mut self, theme: ScrollbarTheme) -> Self {
        self.theme = Some(theme);
        self
    }

    /// Use the 10 px inner channel reserved for menu and popover rows.
    pub fn popover(mut self) -> Self {
        self.variant = ScrollbarVariant::Popover;
        self
    }

    pub fn viewport_bounds(mut self, bounds: Bounds<Pixels>) -> Self {
        self.viewport_bounds = Some(bounds);
        self
    }

    pub fn viewport_from_layout(mut self) -> Self {
        self.use_layout_bounds = true;
        self
    }

    /// Keep the scrollbar visible at rest while the viewport overflows, while
    /// preserving hover and drag thickness/opacity transitions.
    pub fn always_visible(mut self, always: bool) -> Self {
        self.always_visible = always;
        self
    }

    fn track_width(&self) -> Pixels {
        px(HIT_ZONE)
    }
}

impl Element for Scrollbar {
    type RequestLayoutState = ();
    type PrepaintState = Option<PrepaintState>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.position = Position::Absolute;
        style.flex_grow = 1.0;
        style.flex_shrink = 1.0;
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        layout_bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let now = Instant::now();
        let theme = self
            .theme
            .unwrap_or_else(|| ScrollbarTheme::from_base_theme(cx));
        let state_entity = window.use_state(cx, |_, _| ScrollbarState::default());
        let state = state_entity.read(cx).clone();

        let mut axis = self.axis;
        let mut handle = self.handle.clone();
        let mut sticky_block_bounds = None;
        let mut sticky_edge = None;
        let mut scroll_viewport_size = Size::default();
        let mut viewport_bounds = self.viewport_bounds;

        if let Some(sticky) = self.sticky.as_ref() {
            let Some(active) = sticky.active() else {
                state.update(|inner| {
                    inner.clear_geometry();
                });
                return None;
            };
            axis = ScrollbarAxis::Horizontal;
            handle = Some(Rc::new(active.handle.clone()));
            viewport_bounds = Some(active.viewport_bounds);
            sticky_block_bounds = Some(active.block_bounds);
            sticky_edge = Some(active.edge_y);
            scroll_viewport_size = Size {
                width: active.block_bounds.size.width,
                height: active.block_bounds.size.height,
            };
        }

        let Some(handle) = handle else {
            return None;
        };
        let viewport_bounds = viewport_bounds.unwrap_or_else(|| {
            if self.use_layout_bounds {
                layout_bounds
            } else {
                handle.viewport_bounds()
            }
        });
        if viewport_bounds.size.width <= px(0.) || viewport_bounds.size.height <= px(0.) {
            state.update(|inner| inner.clear_geometry());
            return None;
        }
        let content_size = handle.content_size();
        if scroll_viewport_size.width <= px(0.) && scroll_viewport_size.height <= px(0.) {
            scroll_viewport_size = viewport_bounds.size;
        }
        let scrollable = if axis.is_vertical() {
            content_size.height > scroll_viewport_size.height + px(0.5)
        } else {
            content_size.width > scroll_viewport_size.width + px(0.5)
        };
        if !scrollable {
            state.update(|inner| inner.clear_geometry());
            return None;
        }

        let is_sticky = self.sticky.is_some();
        let track_width = self.track_width();
        let (bar_left, bar_right) = if axis.is_horizontal() && is_sticky {
            if let Some(block) = sticky_block_bounds {
                let left = block.left().max(viewport_bounds.left());
                let right = block
                    .right()
                    .min(viewport_bounds.right() - px(HIT_ZONE))
                    .max(left);
                (left, right)
            } else {
                let left = viewport_bounds.left();
                (
                    left,
                    (viewport_bounds.right() - px(HIT_ZONE)).max(left),
                )
            }
        } else if axis.is_horizontal() {
            (viewport_bounds.left(), viewport_bounds.right())
        } else {
            (viewport_bounds.left(), viewport_bounds.right())
        };
        let bar_width = (bar_right - bar_left).max(px(0.));

        // Geometry that does not depend on thumb length yet (needed for hover).
        let hit_zone = if axis.is_vertical() {
            Bounds::new(
                point(
                    viewport_bounds.right() - track_width,
                    viewport_bounds.top(),
                ),
                size(track_width, viewport_bounds.size.height),
            )
        } else if is_sticky {
            let edge_y = sticky_edge.unwrap_or(viewport_bounds.bottom());
            Bounds::new(
                point(bar_left, edge_y - px(HIT_ZONE)),
                size(bar_width, px(HIT_ZONE)),
            )
        } else {
            Bounds::new(
                point(viewport_bounds.left(), viewport_bounds.bottom() - px(HIT_ZONE)),
                size(viewport_bounds.size.width, px(HIT_ZONE)),
            )
        };

        let viewport_activity_changed = self
            .sticky
            .as_ref()
            .is_some_and(|sticky| sticky.take_viewport_moved());
        let pointer = window.mouse_position();
        let pointer_blocked = self
            .sticky
            .as_ref()
            .is_some_and(|sticky| sticky.is_excluded(pointer));
        let hovered = hit_zone.contains(&pointer) && !pointer_blocked;

        // Advance page animation before reading the scroll position.
        let (page_running, page_moved) = {
            let anim = state.take_page_anim();
            if let Some(anim) = anim {
                let elapsed = now.saturating_duration_since(anim.started);
                let progress =
                    (elapsed.as_secs_f32() / PAGE_DURATION.as_secs_f32()).clamp(0.0, 1.0);
                if progress >= 1.0 {
                    let moved = set_axis_offset(&anim.handle, anim.axis, anim.to, handle.offset());
                    (false, moved)
                } else {
                    let eased = ease_out_cubic(progress);
                    let value = anim.from + (anim.to - anim.from) * eased;
                    let moved =
                        set_axis_offset(&anim.handle, anim.axis, value, anim.handle.offset());
                    state.put_page_anim(anim);
                    (true, moved)
                }
            } else {
                (false, false)
            }
        };
        if page_moved {
            let current_view = window.current_view();
            window.defer(cx, move |_, cx| cx.notify(current_view));
        }
        let current_offset = handle.offset();

        let mut inner = state.get();
        if !inner.initialized {
            inner.initialized = true;
            inner.visibility = ScalarAnim::new(0.0);
            inner.thumb_width = ScalarAnim::new(THUMB_REST);
            inner.thumb_alpha = ScalarAnim::new(ALPHA_REST);
            inner.track_alpha = ScalarAnim::new(0.0);
            inner.last_frame = now;
            inner.last_scroll_offset = current_offset;
            inner.last_viewport_offset = self
                .sticky
                .as_ref()
                .map(|sticky| sticky.viewport_handle().offset())
                .unwrap_or_default();
        }
        let dt = now
            .saturating_duration_since(inner.last_frame)
            .as_secs_f32()
            .clamp(0.0, 0.1);
        inner.last_frame = now;

        let scroll_changed = inner.last_scroll_offset != current_offset;
        if scroll_changed || viewport_activity_changed {
            inner.last_scroll_time = Some(now);
            inner.last_scroll_offset = current_offset;
        }
        if let Some(sticky) = self.sticky.as_ref() {
            inner.last_viewport_offset = sticky.viewport_handle().offset();
        }

        let dragging = inner.dragging;
        let page_active = page_running;
        let idle_elapsed = inner
            .last_scroll_time
            .map(|time| now.saturating_duration_since(time));
        let scroll_active = idle_elapsed.is_some_and(|elapsed| elapsed < IDLE_HOLD);
        let pinned_visible = is_sticky || self.always_visible;
        let visible_target = hovered || dragging || page_active || scroll_active || pinned_visible;
        let opacity_now = inner.visibility.current;
        let (opacity, visibility_running) = if pinned_visible {
            inner.visibility.snap(1.0);
            (1.0, false)
        } else {
            let fade_duration = if visible_target {
                STATE_TRANSITION.as_secs_f32() * 1000.0
            } else {
                FADE_OUT.as_secs_f32() * 1000.0
            };
            inner
                .visibility
                .set_target(if visible_target { 1.0 } else { 0.0 }, fade_duration, now);
            inner.visibility.step(now)
        };

        let rest_width = THUMB_REST;
        let rest_track = if axis.is_horizontal() {
            TRACK_ALPHA
        } else {
            0.0
        };
        let (target_width, target_alpha, target_track) = if dragging {
            (THUMB_HOVER, ALPHA_DRAG, TRACK_ALPHA)
        } else if hovered {
            (THUMB_HOVER, ALPHA_HOVER, TRACK_ALPHA)
        } else {
            (rest_width, ALPHA_REST, rest_track)
        };
        let transitioning = opacity_now > 0.001 || visible_target || opacity > 0.001;
        if is_sticky {
            inner.thumb_width.snap(target_width);
            inner.thumb_alpha.snap(target_alpha);
            inner.track_alpha.snap(target_track);
        } else if transitioning {
            inner
                .thumb_width
                .set_target(target_width, STATE_TRANSITION.as_secs_f32() * 1000.0, now);
            inner
                .thumb_alpha
                .set_target(target_alpha, STATE_TRANSITION.as_secs_f32() * 1000.0, now);
            inner
                .track_alpha
                .set_target(target_track, STATE_TRANSITION.as_secs_f32() * 1000.0, now);
        } else {
            inner.thumb_width.snap(target_width);
            inner.thumb_alpha.snap(target_alpha);
            inner.track_alpha.snap(target_track);
        }
        let (thumb_width, width_running) = inner.thumb_width.step(now);
        let (thumb_alpha, alpha_running) = inner.thumb_alpha.step(now);
        let (track_alpha, track_running) = inner.track_alpha.step(now);

        let scroll_size = if axis.is_vertical() {
            content_size.height
        } else {
            content_size.width
        };
        let viewport_size = if axis.is_vertical() {
            scroll_viewport_size.height
        } else {
            scroll_viewport_size.width
        };
        let max_scroll = f32::from((scroll_size - viewport_size).max(px(0.)));
        let offset_axis = if axis.is_vertical() {
            current_offset.y
        } else {
            current_offset.x
        };
        let scroll_pos = (-f32::from(offset_axis)).clamp(0.0, max_scroll);

        let track_len = if axis.is_vertical() {
            f32::from(hit_zone.size.height - px(TRACK_END_INSET * 2.0)).max(0.0)
        } else {
            f32::from(hit_zone.size.width - px(TRACK_END_INSET * 2.0)).max(0.0)
        };
        let ratio = if scroll_size > px(0.) {
            (f32::from(viewport_size) / f32::from(scroll_size)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let min_len = MIN_THUMB.min(track_len);
        let max_len = (track_len * MAX_THUMB_RATIO).max(min_len);
        let target_len = (track_len * ratio).clamp(min_len, max_len);
        if !inner.len_initialized {
            inner.thumb_len = target_len;
            inner.thumb_len_target = target_len;
            inner.len_initialized = true;
        } else {
            inner.thumb_len_target = target_len;
            if opacity <= 0.001 && !visible_target {
                inner.thumb_len = target_len;
            } else if dt > 0.0 {
                let factor = 1.0 - (-LEN_EASE_RATE * dt).exp();
                inner.thumb_len += (target_len - inner.thumb_len) * factor;
                if (target_len - inner.thumb_len).abs() < 0.05 {
                    inner.thumb_len = target_len;
                }
            }
        }
        let thumb_len = inner
            .thumb_len
            .clamp(min_len.min(track_len), max_len.max(min_len.min(track_len)));
        let len_running = (inner.thumb_len - target_len).abs() > 0.05 && opacity > 0.001;

        let track_origin = if axis.is_vertical() {
            f32::from(viewport_bounds.top()) + TRACK_END_INSET
        } else {
            f32::from(bar_left) + TRACK_END_INSET
        };
        let travel = (track_len - thumb_len).max(0.0);
        let thumb_start = if max_scroll > 0.0 {
            scroll_pos / max_scroll * travel
        } else {
            0.0
        };

        let thumb_inset = if self.variant == ScrollbarVariant::Popover {
            (POPOVER_CHANNEL - thumb_width) * 0.5
        } else {
            EDGE_INSET
        };
        let track_inset = thumb_inset;

        let thumb_rect = if axis.is_vertical() {
            Bounds::new(
                point(
                    viewport_bounds.right() - px(thumb_inset) - px(thumb_width),
                    px(track_origin + thumb_start),
                ),
                size(px(thumb_width), px(thumb_len)),
            )
        } else if is_sticky {
            let edge_y = sticky_edge.unwrap_or(viewport_bounds.bottom());
            let thumb_bottom = edge_y - px(STICKY_BOTTOM_GAP);
            Bounds::new(
                point(
                    px(track_origin + thumb_start),
                    thumb_bottom - px(thumb_width),
                ),
                size(px(thumb_len), px(thumb_width)),
            )
        } else {
            let thumb_bottom = viewport_bounds.bottom() - px(thumb_inset);
            Bounds::new(
                point(
                    px(track_origin + thumb_start),
                    thumb_bottom - px(thumb_width),
                ),
                size(px(thumb_len), px(thumb_width)),
            )
        };

        let track_rect = if axis.is_vertical() {
            Bounds::new(
                point(
                    viewport_bounds.right() - px(track_inset) - px(thumb_width),
                    viewport_bounds.top() + px(TRACK_END_INSET),
                ),
                size(
                    px(thumb_width),
                    viewport_bounds.size.height - px(TRACK_END_INSET * 2.0),
                ),
            )
        } else if is_sticky {
            let edge_y = sticky_edge.unwrap_or(viewport_bounds.bottom());
            let track_bottom = edge_y - px(STICKY_BOTTOM_GAP);
            Bounds::new(
                point(
                    bar_left + px(TRACK_END_INSET),
                    track_bottom - px(thumb_width),
                ),
                size(
                    bar_width - px(TRACK_END_INSET * 2.0),
                    px(thumb_width),
                ),
            )
        } else {
            let track_bottom = viewport_bounds.bottom() - px(track_inset);
            Bounds::new(
                point(
                    bar_left + px(TRACK_END_INSET),
                    track_bottom - px(thumb_width),
                ),
                size(
                    bar_width - px(TRACK_END_INSET * 2.0),
                    px(thumb_width),
                ),
            )
        };

        inner.hovered = hovered;
        inner.hit_zone = hit_zone;
        inner.track_rect = track_rect;
        inner.thumb_rect = thumb_rect;
        inner.axis = axis;
        inner.max_scroll = max_scroll;
        inner.scroll_viewport = f32::from(viewport_size);
        inner.track_len = track_len;
        inner.track_origin = track_origin;
        inner.viewport_bounds = viewport_bounds;
        inner.handle = Some(handle.clone());
        inner.theme = theme;
        inner.sticky = is_sticky;
        state.set(inner);

        // Schedule the idle fade exactly once per scroll burst.
        if scroll_active
            && !pinned_visible
            && !hovered
            && !dragging
            && !page_active
            && !state.is_idle_timer_scheduled()
        {
            let remaining = IDLE_HOLD
                .checked_sub(idle_elapsed.unwrap_or_default())
                .unwrap_or_default();
            state.set_idle_timer_scheduled(true);
            let state_for_timer = state.clone();
            let current_view = window.current_view();
            window
                .spawn(cx, async move |cx| {
                    cx.background_executor().timer(remaining).await;
                    state_for_timer.set_idle_timer_scheduled(false);
                    cx.update(|_, cx| cx.notify(current_view)).ok();
                })
                .detach();
        }

        let any_running = visibility_running
            || width_running
            || alpha_running
            || track_running
            || len_running
            || page_active;
        if any_running {
            window.request_animation_frame();
        }

        if opacity > 0.01 {
            window.with_content_mask(
                Some(ContentMask {
                    bounds: viewport_bounds,
                }),
                |window| window.insert_hitbox(hit_zone, HitboxBehavior::Normal),
            );
        }

        let ink = theme.ink;
        Some(PrepaintState {
            state: state.clone(),
            axis,
            viewport_bounds,
            hit_zone,
            track_rect,
            thumb_rect,
            opacity,
            thumb_alpha,
            track_alpha,
            ink,
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        _cx: &mut App,
    ) {
        let Some(prepaint) = prepaint else {
            return;
        };
        let state = prepaint.state.clone();
        let view_id = window.current_view();

        if prepaint.opacity > 0.001 {
            if prepaint.track_alpha > 0.001 {
                paint_quad(
                    window,
                    prepaint.track_rect,
                    prepaint
                        .ink
                        .opacity(prepaint.track_alpha * prepaint.opacity),
                );
            }
            paint_quad(
                window,
                prepaint.thumb_rect,
                prepaint
                    .ink
                    .opacity(prepaint.thumb_alpha * prepaint.opacity),
            );
        }

        let hit_zone = prepaint.hit_zone;
        let track_rect = prepaint.track_rect;
        let thumb_rect = prepaint.thumb_rect;
        let axis = prepaint.axis;
        let track_origin = f32::from(if axis.is_vertical() {
            hit_zone.top() + px(TRACK_END_INSET)
        } else {
            hit_zone.left() + px(TRACK_END_INSET)
        });
        let track_len = if axis.is_vertical() {
            f32::from(hit_zone.size.height - px(TRACK_END_INSET * 2.0)).max(0.0)
        } else {
            f32::from(hit_zone.size.width - px(TRACK_END_INSET * 2.0)).max(0.0)
        };
        let viewport_bounds = prepaint.viewport_bounds;

        let sticky_for_events = self.sticky.clone();

        // Hover and drag tracking. Registered even while hidden so entering the
        // 16 px zone reveals the bar without any idle repaint.
        window.on_mouse_event({
            let state = state.clone();
            let sticky = sticky_for_events.clone();
            move |event: &MouseMoveEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                let snapshot = state.get();
                let hovered = snapshot.hit_zone.contains(&event.position)
                    && !sticky
                        .as_ref()
                        .is_some_and(|sticky| sticky.is_excluded(event.position));
                let mut notify = false;
                if snapshot.dragging {
                    if let Some(handle) = snapshot.handle.clone() {
                        let travel = (snapshot.track_len - snapshot.thumb_len()).max(0.0);
                        if travel > 0.5 && snapshot.max_scroll > 0.0 {
                            let pointer = if snapshot.axis.is_vertical() {
                                f32::from(event.position.y)
                            } else {
                                f32::from(event.position.x)
                            };
                            let start = (pointer - snapshot.track_origin - snapshot.drag_grab)
                                .clamp(0.0, travel);
                            let scroll = start / travel * snapshot.max_scroll;
                            let current = handle.offset();
                            let changed =
                                set_axis_offset(&handle, snapshot.axis, scroll, current);
                            if changed {
                                state.update(|inner| {
                                    inner.last_scroll_offset = handle.offset();
                                    inner.last_scroll_time = Some(Instant::now());
                                });
                                cx.notify(view_id);
                            }
                        }
                        cx.stop_propagation();
                        window.refresh();
                        return;
                    }
                }
                if snapshot.hovered != hovered {
                    state.update(|inner| inner.hovered = hovered);
                    notify = true;
                }
                if notify {
                    cx.notify(view_id);
                }
            }
        });

        window.on_mouse_event({
            let state = state.clone();
            let sticky = sticky_for_events.clone();
            move |event: &MouseDownEvent, phase, _, cx| {
                if !phase.bubble() || event.button != MouseButton::Left {
                    return;
                }
                let snapshot = state.get();
                if !snapshot.hit_zone.contains(&event.position) {
                    return;
                }
                if sticky
                    .as_ref()
                    .is_some_and(|sticky| sticky.is_excluded(event.position))
                {
                    return;
                }
                if snapshot.visibility.current <= 0.01 && !snapshot.hovered {
                    return;
                }
                let Some(handle) = snapshot.handle.clone() else {
                    return;
                };
                cx.stop_propagation();
                if snapshot.thumb_rect.contains(&event.position) {
                    let pointer = if snapshot.axis.is_vertical() {
                        f32::from(event.position.y)
                    } else {
                        f32::from(event.position.x)
                    };
                    let thumb_origin = if snapshot.axis.is_vertical() {
                        f32::from(snapshot.thumb_rect.top())
                    } else {
                        f32::from(snapshot.thumb_rect.left())
                    };
                    handle.start_drag();
                    state.update(|inner| {
                        inner.dragging = true;
                        inner.drag_grab = pointer - thumb_origin;
                        inner.last_scroll_time = Some(Instant::now());
                    });
                    cx.notify(view_id);
                } else {
                    let pointer = if snapshot.axis.is_vertical() {
                        f32::from(event.position.y)
                    } else {
                        f32::from(event.position.x)
                    };
                    let thumb_origin = if snapshot.axis.is_vertical() {
                        f32::from(snapshot.thumb_rect.top())
                    } else {
                        f32::from(snapshot.thumb_rect.left())
                    };
                    let current = (-f32::from(if snapshot.axis.is_vertical() {
                        handle.offset().y
                    } else {
                        handle.offset().x
                    }))
                    .clamp(0.0, snapshot.max_scroll);
                    let delta = snapshot.scroll_viewport * PAGE_FRACTION;
                    let target = if pointer < thumb_origin {
                        current - delta
                    } else {
                        current + delta
                    }
                    .clamp(0.0, snapshot.max_scroll);
                    if (target - current).abs() > 0.5 {
                        if cx.reduce_motion() {
                            set_axis_offset(&handle, snapshot.axis, target, handle.offset());
                            state.update(|inner| {
                                inner.last_scroll_offset = handle.offset();
                                inner.last_scroll_time = Some(Instant::now());
                            });
                        } else {
                            state.put_page_anim(PageAnim {
                                from: current,
                                to: target,
                                started: Instant::now(),
                                axis: snapshot.axis,
                                handle,
                            });
                            state.update(|inner| {
                                inner.last_scroll_time = Some(Instant::now());
                            });
                        }
                        cx.notify(view_id);
                    }
                }
            }
        });

        window.on_mouse_event({
            let state = state.clone();
            move |event: &MouseUpEvent, phase, _, cx| {
                if !phase.bubble() || event.button != MouseButton::Left {
                    return;
                }
                if !state.is_dragging() {
                    return;
                }
                if let Some(handle) = state.current_handle() {
                    handle.end_drag();
                }
                state.update(|inner| {
                    inner.dragging = false;
                    inner.last_scroll_time = Some(Instant::now());
                });
                cx.notify(view_id);
            }
        });

        window.on_mouse_event({
            let state = state.clone();
            move |event: &ScrollEvent, phase, _, cx| {
                if !phase.bubble() || !viewport_bounds.contains(&event.position) {
                    return;
                }
                let Some(handle) = state.current_handle() else {
                    return;
                };
                let offset = handle.offset();
                if state.last_scroll_offset() != offset {
                    state.update(|inner| {
                        inner.last_scroll_offset = offset;
                        inner.last_scroll_time = Some(Instant::now());
                    });
                    cx.notify(view_id);
                }
            }
        });

        // Touch and mouse drag both end if the pointer is released outside the
        // window; `on_mouse_event` receives the up event regardless of bounds.
        let _ = (track_origin, track_len, track_rect, thumb_rect);
    }
}

#[doc(hidden)]
pub struct PrepaintState {
    state: ScrollbarState,
    axis: ScrollbarAxis,
    viewport_bounds: Bounds<Pixels>,
    hit_zone: Bounds<Pixels>,
    track_rect: Bounds<Pixels>,
    thumb_rect: Bounds<Pixels>,
    opacity: f32,
    thumb_alpha: f32,
    track_alpha: f32,
    ink: Hsla,
}

fn paint_quad(window: &mut Window, bounds: Bounds<Pixels>, color: Hsla) {
    if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) || color.a <= 0.001 {
        return;
    }
    let radius = bounds.size.width.min(bounds.size.height) * 0.5;
    window.paint_quad(fill(bounds, color).corner_radii(radius));
}

fn set_axis_offset(
    handle: &Rc<dyn ScrollbarHandle>,
    axis: ScrollbarAxis,
    scroll: f32,
    current: Point<Pixels>,
) -> bool {
    let next = if axis.is_vertical() {
        point(current.x, px(-scroll))
    } else {
        point(px(-scroll), current.y)
    };
    if next == current {
        false
    } else {
        handle.set_offset(next);
        true
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

#[derive(Clone, Copy, Debug)]
struct ScalarAnim {
    current: f32,
    from: f32,
    target: f32,
    started: Instant,
    duration_ms: f32,
    initialized: bool,
}

impl ScalarAnim {
    fn new(initial: f32) -> Self {
        let now = Instant::now();
        Self {
            current: initial,
            from: initial,
            target: initial,
            started: now,
            duration_ms: 0.0,
            initialized: true,
        }
    }

    fn set_target(&mut self, target: f32, duration_ms: f32, now: Instant) {
        if !self.initialized {
            *self = Self::new(target);
            return;
        }
        if (self.target - target).abs() < 0.0001 {
            return;
        }
        self.from = self.current;
        self.target = target;
        self.started = now;
        self.duration_ms = duration_ms.max(0.0);
    }

    fn snap(&mut self, target: f32) {
        self.current = target;
        self.from = target;
        self.target = target;
        self.duration_ms = 0.0;
        self.initialized = true;
    }

    fn step(&mut self, now: Instant) -> (f32, bool) {
        if !self.initialized {
            return (self.current, false);
        }
        if (self.current - self.target).abs() < 0.0001 {
            self.current = self.target;
            return (self.current, false);
        }
        let t = if self.duration_ms <= 0.0 {
            1.0
        } else {
            now.saturating_duration_since(self.started).as_secs_f32() * 1000.0 / self.duration_ms
        };
        if t >= 1.0 {
            self.current = self.target;
            return (self.current, false);
        }
        let eased = ease_out_cubic(t.clamp(0.0, 1.0));
        self.current = self.from + (self.target - self.from) * eased;
        (self.current, true)
    }
}

#[derive(Clone)]
struct PageAnim {
    from: f32,
    to: f32,
    started: Instant,
    axis: ScrollbarAxis,
    handle: Rc<dyn ScrollbarHandle>,
}

#[derive(Clone)]
struct ScrollbarState(Rc<RefCell<Inner>>);

impl Default for ScrollbarState {
    fn default() -> Self {
        let now = Instant::now();
        Self(Rc::new(RefCell::new(Inner {
            initialized: false,
            visibility: ScalarAnim {
                current: 0.0,
                from: 0.0,
                target: 0.0,
                started: now,
                duration_ms: 0.0,
                initialized: false,
            },
            thumb_width: ScalarAnim {
                current: THUMB_REST,
                from: THUMB_REST,
                target: THUMB_REST,
                started: now,
                duration_ms: 0.0,
                initialized: false,
            },
            thumb_alpha: ScalarAnim {
                current: ALPHA_REST,
                from: ALPHA_REST,
                target: ALPHA_REST,
                started: now,
                duration_ms: 0.0,
                initialized: false,
            },
            track_alpha: ScalarAnim {
                current: 0.0,
                from: 0.0,
                target: 0.0,
                started: now,
                duration_ms: 0.0,
                initialized: false,
            },
            thumb_len: 0.0,
            thumb_len_target: 0.0,
            len_initialized: false,
            last_frame: now,
            last_scroll_offset: Point::default(),
            last_viewport_offset: Point::default(),
            last_scroll_time: None,
            hovered: false,
            dragging: false,
            drag_grab: 0.0,
            page_anim: None,
            idle_timer_scheduled: false,
            hit_zone: Bounds::default(),
            track_rect: Bounds::default(),
            thumb_rect: Bounds::default(),
            axis: ScrollbarAxis::Vertical,
            max_scroll: 0.0,
            scroll_viewport: 0.0,
            track_len: 0.0,
            track_origin: 0.0,
            viewport_bounds: Bounds::default(),
            handle: None,
            theme: ScrollbarTheme::new(
                gpui::hsla(0.0, 0.0, 0.0, 1.0),
                gpui::hsla(0.0, 0.0, 1.0, 1.0),
            ),
            sticky: false,
            floating: false,
        })))
    }
}

struct Inner {
    initialized: bool,
    visibility: ScalarAnim,
    thumb_width: ScalarAnim,
    thumb_alpha: ScalarAnim,
    track_alpha: ScalarAnim,
    thumb_len: f32,
    thumb_len_target: f32,
    len_initialized: bool,
    last_frame: Instant,
    last_scroll_offset: Point<Pixels>,
    last_viewport_offset: Point<Pixels>,
    last_scroll_time: Option<Instant>,
    hovered: bool,
    dragging: bool,
    drag_grab: f32,
    page_anim: Option<PageAnim>,
    idle_timer_scheduled: bool,
    hit_zone: Bounds<Pixels>,
    track_rect: Bounds<Pixels>,
    thumb_rect: Bounds<Pixels>,
    axis: ScrollbarAxis,
    max_scroll: f32,
    scroll_viewport: f32,
    track_len: f32,
    track_origin: f32,
    viewport_bounds: Bounds<Pixels>,
    handle: Option<Rc<dyn ScrollbarHandle>>,
    theme: ScrollbarTheme,
    sticky: bool,
    floating: bool,
}

impl Inner {
    fn clear_geometry(&mut self) {
        self.hit_zone = Bounds::default();
        self.track_rect = Bounds::default();
        self.thumb_rect = Bounds::default();
        self.hovered = false;
        self.dragging = false;
        self.page_anim = None;
        self.max_scroll = 0.0;
    }

    fn thumb_len(&self) -> f32 {
        self.thumb_len
    }
}

impl ScrollbarState {
    fn get(&self) -> Inner {
        let inner = self.0.borrow();
        Inner {
            initialized: inner.initialized,
            visibility: inner.visibility,
            thumb_width: inner.thumb_width,
            thumb_alpha: inner.thumb_alpha,
            track_alpha: inner.track_alpha,
            thumb_len: inner.thumb_len,
            thumb_len_target: inner.thumb_len_target,
            len_initialized: inner.len_initialized,
            last_frame: inner.last_frame,
            last_scroll_offset: inner.last_scroll_offset,
            last_viewport_offset: inner.last_viewport_offset,
            last_scroll_time: inner.last_scroll_time,
            hovered: inner.hovered,
            dragging: inner.dragging,
            drag_grab: inner.drag_grab,
            page_anim: inner.page_anim.clone(),
            idle_timer_scheduled: inner.idle_timer_scheduled,
            hit_zone: inner.hit_zone,
            track_rect: inner.track_rect,
            thumb_rect: inner.thumb_rect,
            axis: inner.axis,
            max_scroll: inner.max_scroll,
            scroll_viewport: inner.scroll_viewport,
            track_len: inner.track_len,
            track_origin: inner.track_origin,
            viewport_bounds: inner.viewport_bounds,
            handle: inner.handle.clone(),
            theme: inner.theme,
            sticky: inner.sticky,
            floating: inner.floating,
        }
    }

    fn set(&self, inner: Inner) {
        *self.0.borrow_mut() = inner;
    }

    fn update(&self, f: impl FnOnce(&mut Inner)) {
        f(&mut self.0.borrow_mut());
    }

    fn take_page_anim(&self) -> Option<PageAnim> {
        self.0.borrow_mut().page_anim.take()
    }

    fn put_page_anim(&self, anim: PageAnim) {
        self.0.borrow_mut().page_anim = Some(anim);
    }

    fn is_idle_timer_scheduled(&self) -> bool {
        self.0.borrow().idle_timer_scheduled
    }

    fn set_idle_timer_scheduled(&self, scheduled: bool) {
        self.0.borrow_mut().idle_timer_scheduled = scheduled;
    }

    fn is_dragging(&self) -> bool {
        self.0.borrow().dragging
    }

    fn current_handle(&self) -> Option<Rc<dyn ScrollbarHandle>> {
        self.0.borrow().handle.clone()
    }

    fn last_scroll_offset(&self) -> Point<Pixels> {
        self.0.borrow().last_scroll_offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_length_respects_min_and_max() {
        let track = 1000.0_f32;
        let min_len = MIN_THUMB.min(track);
        let max_len = (track * MAX_THUMB_RATIO).max(min_len);
        assert_eq!(min_len, 32.0);
        assert_eq!(max_len, 400.0);
        assert_eq!((track * 0.01).clamp(min_len, max_len), 32.0);
        assert_eq!((track * 0.95).clamp(min_len, max_len), 400.0);
    }

    #[test]
    fn easing_reaches_target_without_overshoot() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        let mid = ease_out_cubic(0.5);
        assert!(mid > 0.5 && mid < 1.0);
    }

    #[test]
    fn scalar_animation_snaps_after_duration() {
        let now = Instant::now();
        let mut anim = ScalarAnim::new(0.0);
        anim.set_target(1.0, 150.0, now);
        let (value, running) = anim.step(now + Duration::from_millis(75));
        assert!(running);
        assert!(value > 0.0 && value < 1.0);
        let (value, running) = anim.step(now + Duration::from_millis(200));
        assert!(!running);
        assert_eq!(value, 1.0);
    }

    #[test]
    fn sticky_exclusions_block_interaction_and_reset_per_frame() {
        let sticky = StickyViewport::new(ScrollHandle::new());
        let control = Bounds::new(point(px(40.), px(90.)), size(px(28.), px(18.)));
        sticky.begin_frame();
        sticky.exclude(control);
        assert!(sticky.is_excluded(point(px(50.), px(100.))));
        assert!(!sticky.is_excluded(point(px(10.), px(10.))));
        sticky.begin_frame();
        assert!(!sticky.is_excluded(point(px(50.), px(100.))));
    }

    #[test]
    fn solid_thumb_matches_light_and_dark_tokens() {
        let light = ScrollbarTheme::new(
            gpui::rgb(0x161616).into(),
            gpui::rgb(0xffffff).into(),
        );
        let light_rgb = light.solid.to_rgb();
        let channel = (light_rgb.r * 255.0).round() as u8;
        assert!((0xd0..=0xdc).contains(&channel), "light solid {channel:#x}");

        let dark = ScrollbarTheme::new(
            gpui::rgb(0xf4f9ff).into(),
            gpui::rgb(0x161922).into(),
        );
        let dark_rgb = dark.solid.to_rgb();
        assert!(dark_rgb.r > 0.2 && dark_rgb.r < 0.6);
    }
}
