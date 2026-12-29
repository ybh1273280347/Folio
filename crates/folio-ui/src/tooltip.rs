//! Unified grouped tooltip (label) system for Folio and its owned crates.
//!
//! Enforces consistent label ergonomics across every toolbar, icon button, and
//! truncated list row (Plan A: brisk & balanced):
//! - 320 ms open delay on a cold trigger; moving to another trigger resets wait.
//! - Once visible in a group, moving to an adjacent trigger in the same group
//!   updates text and position immediately in place (no fade-out / fade-in).
//! - Leaving the group hides immediately (50 ms fade-out) while keeping a 300 ms
//!   warm window for that group; after 300 ms, the 320 ms delay resumes.
//! - Pressing a trigger hides its label and suppresses re-show until the pointer
//!   leaves that trigger.
//! - Keyboard focus shows the label immediately (0 ms); Escape hides it.
//! - Touch long press shows immediately and hides on release/cancel.
//! - Enter fade 100 ms, exit fade 50 ms (no spatial travel; naturally safe for
//!   reduced motion).
//!
//! Uses an internal non-occluding child `Hitbox` per trigger so it never
//! collides with a caller element's own `.on_hover(...)` or `.on_mouse_down(...)`
//! listeners, and stays fully compatible with GPUI's view paint cache.

use std::{
    cell::Cell,
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyTooltip, AnyView, App, AppContext as _, Bounds, BoxShadow, Context, DispatchPhase, Div,
    ElementId, EmptyView, Entity, FocusHandle, Global, GlobalElementId, Hitbox, HitboxBehavior,
    Hsla, InteractiveElement, IntoElement, KeyDownEvent, LongPressEvent, ModifiersChangedEvent,
    MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Render, Role, ScrollEvent, SharedString,
    Stateful, StatefulInteractiveElement, Styled, TouchPhase, WeakEntity, Window, WindowId, canvas,
    deferred, div, px,
};
use gpui_kit::{
    base::{Placement, Root, RootPlugin, TooltipPositioner},
    component::ActiveTheme as _,
};

use crate::{
    HoverIntentClock, LABEL_ENTER_MS, LABEL_EXIT_MS, LABEL_OPEN_DELAY_MS, LABEL_WARM_WINDOW_MS,
    RADIUS, SPACING, is_instant_hover_modifier,
};

const FOLIO_TOOLTIP_PRIORITY: usize = 220;
const UNGROUPED_KEY: &str = "";

/// Theme tokens for Folio's unified tooltip chrome.
#[derive(Clone, Debug)]
pub struct FolioTooltipTheme {
    pub bg: Hsla,
    pub fg: Hsla,
    pub border: Hsla,
    pub shadow: Vec<BoxShadow>,
    pub font_family: Option<SharedString>,
}

impl Global for FolioTooltipTheme {}

/// Install or update the global Folio tooltip theme (call whenever the app palette changes).
pub fn set_tooltip_theme(theme: FolioTooltipTheme, cx: &mut App) {
    cx.set_global(theme);
}

#[derive(Clone, Debug)]
struct PendingTruncation {
    text: SharedString,
    font_size: Pixels,
    run: gpui::TextRun,
    max_width: Pixels,
}

#[derive(Clone, Debug)]
struct TruncationState {
    truncated: bool,
    pending: Option<PendingTruncation>,
}

/// Shared per-row probe populated during prepaint by [`measure_text_truncation`]
/// and evaluated lazily on hover so non-hovered and off-screen rows do zero
/// text shaping per frame.
#[derive(Clone, Debug)]
pub struct TruncationProbe {
    state: Rc<std::cell::RefCell<TruncationState>>,
    always_show: bool,
}

impl Default for TruncationProbe {
    fn default() -> Self {
        Self::new()
    }
}

impl TruncationProbe {
    /// Creates a probe that only enables its tooltip when measured text width
    /// exceeds the container's painted pixel width.
    pub fn new() -> Self {
        Self {
            state: Rc::new(std::cell::RefCell::new(TruncationState {
                truncated: false,
                pending: None,
            })),
            always_show: false,
        }
    }

    /// Creates a probe that enables its tooltip either when `always_show` is
    /// true (for example, when showing a full path that differs from the tab
    /// title) or when the rendered text overflows its box.
    pub fn with_fallback(always_show: bool) -> Self {
        Self {
            state: Rc::new(std::cell::RefCell::new(TruncationState {
                truncated: always_show,
                pending: None,
            })),
            always_show,
        }
    }

    pub fn set_truncated(&self, truncated: bool) {
        let mut state = self.state.borrow_mut();
        state.truncated = self.always_show || truncated;
        state.pending = None;
    }

    fn set_pending(
        &self,
        text: SharedString,
        font_size: Pixels,
        run: gpui::TextRun,
        max_width: Pixels,
    ) {
        let mut state = self.state.borrow_mut();
        state.truncated = self.always_show;
        state.pending = Some(PendingTruncation {
            text,
            font_size,
            run,
            max_width,
        });
    }

    pub fn is_enabled(&self) -> bool {
        self.always_show || self.state.borrow().truncated
    }

    fn is_enabled_in(&self, window: &Window) -> bool {
        if self.always_show {
            return true;
        }
        let mut state = self.state.borrow_mut();
        if let Some(pending) = state.pending.take() {
            let shaped = window.text_system().shape_line(
                pending.text,
                pending.font_size,
                &[pending.run],
                None,
            );
            // Tiny 0.5 px safety margin avoids subpixel rounding false positives
            // while catching any visible ellipsis truncation across CJK & ASCII.
            state.truncated = shaped.width() > pending.max_width + px(0.5);
        }
        state.truncated
    }
}

/// Zero-layout overlay placed inside a single-line `.overflow_hidden().text_ellipsis()`
/// text container to record whether `text` actually overflows its painted pixel width.
/// Text shaping is deferred until hover evaluation, and off-screen rows are skipped
/// completely during prepaint.
pub fn measure_text_truncation(
    text: impl Into<SharedString>,
    probe: TruncationProbe,
) -> impl IntoElement {
    let text: SharedString = text.into();
    canvas(
        move |bounds, window, _| {
            if probe.always_show {
                probe.set_truncated(true);
                return;
            }
            if text.is_empty()
                || bounds.size.width <= px(0.0)
                || !window.content_mask().bounds.intersects(&bounds)
            {
                probe.set_truncated(false);
                return;
            }
            let style = window.text_style();
            let font_size = style.font_size.to_pixels(window.rem_size());
            let run = style.to_run(text.len());
            probe.set_pending(text.clone(), font_size, run, bounds.size.width);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

#[derive(Default)]
struct FolioTooltipRegistry {
    hosts: HashMap<WindowId, WeakEntity<FolioTooltipHost>>,
}

impl Global for FolioTooltipRegistry {}

/// Register the per-window Folio tooltip overlay plugin on `gpui_kit::base::Root`.
/// Call once during application initialization (`ui::init`).
pub fn init_tooltips(cx: &mut App) {
    if !cx.has_global::<FolioTooltipRegistry>() {
        cx.set_global(FolioTooltipRegistry::default());
    }
    Root::register_plugin(cx, FolioTooltipPlugin::new);
}

fn host_for_window(window: &Window, cx: &App) -> Option<Entity<FolioTooltipHost>> {
    cx.try_global::<FolioTooltipRegistry>()?
        .hosts
        .get(&window.window_handle().window_id())
        .and_then(WeakEntity::upgrade)
}

/// Immediately hide any active or pending Folio tooltip in `window`
/// (for example when a peek panel or context menu opens over the same trigger).
pub fn hide_window_tooltip(window: &Window, cx: &mut App) {
    if let Some(host) = host_for_window(window, cx) {
        host.update(cx, |host, cx| host.hide_immediate(cx));
    }
}

#[derive(Clone, Debug)]
struct HoveredTrigger {
    id: GlobalElementId,
    group: SharedString,
    text: SharedString,
    bounds: Bounds<Pixels>,
    placement: Option<Placement>,
    hitbox: Hitbox,
}

#[derive(Clone, Copy, Debug)]
struct FadeState {
    from: f32,
    to: f32,
    started: Instant,
    duration: Duration,
}

impl FadeState {
    fn sample(&self, now: Instant) -> (f32, bool) {
        let dur = self.duration.as_secs_f32();
        if dur <= f32::EPSILON {
            return (self.to, false);
        }
        let t = (now.saturating_duration_since(self.started).as_secs_f32() / dur).clamp(0.0, 1.0);
        // Ease-out cubic on fade-in, immediate linear drop on fade-out so close feels snappier.
        let shaped = if self.to > self.from {
            let rem = 1.0 - t;
            1.0 - rem.powi(3)
        } else {
            t
        };
        let value = (self.from + (self.to - self.from) * shaped).clamp(0.0, 1.0);
        (value, t < 1.0)
    }
}

struct FolioTooltipHost {
    active_trigger: Option<GlobalElementId>,
    active_group: SharedString,
    text: SharedString,
    bounds: Bounds<Pixels>,
    placement: Option<Placement>,
    open: bool,
    opacity: f32,
    fade: Option<FadeState>,
    warm_group: Option<(SharedString, Instant)>,
    suppressed_trigger: Option<GlobalElementId>,
    focus_trigger: Option<GlobalElementId>,
    long_press_trigger: Option<GlobalElementId>,
    /// Nested stack of currently hovered triggers (innermost/latest on top).
    hovered_stack: Vec<HoveredTrigger>,
    /// Trigger currently waiting on a cold open timer (flushed immediately on Ctrl press).
    pending_trigger: Option<HoveredTrigger>,
    clock: HoverIntentClock,
    native_placeholder: Option<AnyView>,
}

impl FolioTooltipHost {
    fn new() -> Self {
        Self {
            active_trigger: None,
            active_group: SharedString::new_static(UNGROUPED_KEY),
            text: SharedString::new_static(""),
            bounds: Bounds::default(),
            placement: None,
            open: false,
            opacity: 0.0,
            fade: None,
            warm_group: None,
            suppressed_trigger: None,
            focus_trigger: None,
            long_press_trigger: None,
            hovered_stack: Vec::new(),
            pending_trigger: None,
            clock: HoverIntentClock::new(),
            native_placeholder: None,
        }
    }

    fn current_opacity(&mut self, now: Instant) -> (f32, bool) {
        if let Some(fade) = self.fade {
            let (value, active) = fade.sample(now);
            self.opacity = value;
            if !active {
                self.fade = None;
            }
            (value, active)
        } else {
            (self.opacity, false)
        }
    }

    fn has_visible(&self) -> bool {
        self.open || self.opacity > 0.001 || self.fade.is_some()
    }

    fn start_fade(&mut self, to: f32, duration_ms: u32, now: Instant) {
        let (from, _) = self.current_opacity(now);
        if (to - from).abs() <= 0.001 || duration_ms == 0 {
            self.opacity = to;
            self.fade = None;
        } else {
            self.fade = Some(FadeState {
                from,
                to,
                started: now,
                duration: Duration::from_millis(duration_ms as u64),
            });
        }
    }

    fn is_group_warm(&self, group: &SharedString, now: Instant) -> bool {
        !group.is_empty()
            && self
                .warm_group
                .as_ref()
                .is_some_and(|(g, until)| g == group && now <= *until)
    }

    /// Keep active trigger geometry fresh across repaints without interrupting
    /// a running dwell timer on subpixel or minor layout adjustments.
    fn sync_trigger_geometry(
        &mut self,
        id: &GlobalElementId,
        text: &SharedString,
        bounds: Bounds<Pixels>,
        hitbox: &Hitbox,
    ) {
        if let Some(entry) = self.hovered_stack.iter_mut().find(|e| &e.id == id) {
            entry.bounds = bounds;
            entry.text = text.clone();
            entry.hitbox = hitbox.clone();
        }
        if self.active_trigger.as_ref() == Some(id) {
            self.bounds = bounds;
            if self.open && !text.is_empty() {
                self.text = text.clone();
            }
        }
    }

    fn activate_hovered(
        &mut self,
        entry: HoveredTrigger,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        if self.suppressed_trigger.as_ref() == Some(&entry.id) || entry.text.is_empty() {
            return;
        }
        if self.active_trigger.as_ref() == Some(&entry.id) && self.open {
            self.text = entry.text;
            self.bounds = entry.bounds;
            self.placement = entry.placement;
            return;
        }

        let same_group_visible =
            self.open && !entry.group.is_empty() && self.active_group == entry.group;
        let same_group_warm = self.is_group_warm(&entry.group, now);

        self.active_trigger = Some(entry.id.clone());
        self.focus_trigger = None;

        if same_group_visible {
            // Already visible in this group: move and change text in place with zero flicker.
            self.clock.cancel();
            self.pending_trigger = None;
            self.text = entry.text;
            self.bounds = entry.bounds;
            self.placement = entry.placement;
            self.opacity = 1.0;
            self.fade = None;
            self.warm_group = None;
            cx.notify();
            return;
        }

        if same_group_warm || is_instant_hover_modifier(window.modifiers()) {
            // Within the group warm window or Ctrl+hover instant trigger: show immediately.
            self.clock.cancel();
            self.pending_trigger = None;
            let was_fading_out = same_group_warm && self.opacity > 0.05;
            self.active_group = entry.group;
            self.text = entry.text;
            self.bounds = entry.bounds;
            self.placement = entry.placement;
            self.open = true;
            self.warm_group = None;
            if was_fading_out {
                // Seamless in-place handoff across a toolbar gap.
                self.opacity = 1.0;
                self.fade = None;
            } else {
                self.start_fade(1.0, LABEL_ENTER_MS, now);
            }
            cx.notify();
            return;
        }

        // Cold trigger or crossing into a different group: hide any other group's
        // tooltip immediately and start a fresh wait.
        if self.open {
            self.open = false;
            self.start_fade(0.0, LABEL_EXIT_MS, now);
            cx.notify();
        }

        self.pending_trigger = Some(entry.clone());
        let expected_trigger = entry.id;
        let group = entry.group;
        let text = entry.text;
        let bounds = entry.bounds;
        let placement = entry.placement;
        self.clock.arm(|token| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(LABEL_OPEN_DELAY_MS))
                    .await;
                let _ = this.update(cx, |host, cx| {
                    if !host.clock.is_current(token) {
                        return;
                    }
                    if host.active_trigger.as_ref() != Some(&expected_trigger) {
                        return;
                    }
                    if host.suppressed_trigger.as_ref() == Some(&expected_trigger) {
                        return;
                    }
                    host.pending_trigger = None;
                    let latest = host
                        .hovered_stack
                        .iter()
                        .rev()
                        .find(|e| e.id == expected_trigger);
                    host.active_group = group;
                    host.text = latest.map(|e| e.text.clone()).unwrap_or(text);
                    host.bounds = latest.map(|e| e.bounds).unwrap_or(bounds);
                    host.placement = placement;
                    host.open = true;
                    host.warm_group = None;
                    host.start_fade(1.0, LABEL_ENTER_MS, Instant::now());
                    cx.notify();
                });
            })
        });
    }

    fn flush_pending_instant(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_trigger.clone() else {
            return;
        };
        if self.open
            || self.active_trigger.as_ref() != Some(&pending.id)
            || self.suppressed_trigger.as_ref() == Some(&pending.id)
            || !pending.hitbox.is_hovered(window)
        {
            return;
        }
        self.clock.cancel();
        self.pending_trigger = None;
        let latest = self
            .hovered_stack
            .iter()
            .rev()
            .find(|e| e.id == pending.id);
        self.active_group = pending.group;
        self.text = latest.map(|e| e.text.clone()).unwrap_or(pending.text);
        self.bounds = latest.map(|e| e.bounds).unwrap_or(pending.bounds);
        self.placement = pending.placement;
        self.open = true;
        self.warm_group = None;
        self.start_fade(1.0, LABEL_ENTER_MS, Instant::now());
        cx.notify();
    }

    fn finish_leave(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.clock.cancel();
        self.pending_trigger = None;
        self.active_trigger = None;
        if self.open {
            if !self.active_group.is_empty() {
                self.warm_group = Some((
                    self.active_group.clone(),
                    now + Duration::from_millis(LABEL_WARM_WINDOW_MS),
                ));
            }
            self.open = false;
            self.start_fade(0.0, LABEL_EXIT_MS, now);
            cx.notify();
        }
    }

    fn on_hover(
        &mut self,
        entry: HoveredTrigger,
        hovered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if hovered {
            self.hovered_stack.retain(|e| e.id != entry.id);
            self.hovered_stack.push(entry.clone());
            self.activate_hovered(entry, window, cx);
        } else {
            if self.suppressed_trigger.as_ref() == Some(&entry.id) {
                self.suppressed_trigger = None;
            }
            self.hovered_stack
                .retain(|e| e.id != entry.id && e.hitbox.is_hovered(window));
            if self.active_trigger.as_ref() != Some(&entry.id) {
                return;
            }
            if let Some(fallback) = self
                .hovered_stack
                .iter()
                .rev()
                .find(|e| self.suppressed_trigger.as_ref() != Some(&e.id))
                .cloned()
            {
                self.activate_hovered(fallback, window, cx);
            } else {
                self.finish_leave(cx);
            }
        }
    }

    /// Prune any hovered entries whose hitboxes are no longer under the pointer
    /// (for example when a hovered element unmounts or scrolls out of view).
    fn prune_stale_hovered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus_trigger.is_some() || self.long_press_trigger.is_some() {
            return;
        }
        let before = self.hovered_stack.len();
        self.hovered_stack.retain(|e| e.hitbox.is_hovered(window));
        if let Some(sup) = self.suppressed_trigger.as_ref()
            && !self.hovered_stack.iter().any(|e| &e.id == sup)
        {
            self.suppressed_trigger = None;
        }
        let Some(active) = self.active_trigger.clone() else {
            return;
        };
        if self.hovered_stack.iter().any(|e| e.id == active) {
            return;
        }
        if before > 0 || self.open || self.active_trigger.is_some() {
            if let Some(fallback) = self
                .hovered_stack
                .iter()
                .rev()
                .find(|e| self.suppressed_trigger.as_ref() != Some(&e.id))
                .cloned()
            {
                self.activate_hovered(fallback, window, cx);
            } else {
                self.finish_leave(cx);
            }
        }
    }

    fn on_press(&mut self, trigger: GlobalElementId, cx: &mut Context<Self>) {
        self.clock.cancel();
        self.pending_trigger = None;
        self.suppressed_trigger = Some(trigger);
        self.warm_group = None;
        let changed = self.open || self.opacity > 0.0 || self.fade.is_some();
        self.open = false;
        self.opacity = 0.0;
        self.fade = None;
        if changed {
            cx.notify();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_focus(
        &mut self,
        trigger: GlobalElementId,
        group: SharedString,
        text: SharedString,
        bounds: Bounds<Pixels>,
        placement: Option<Placement>,
        focused: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        if focused {
            if !window.last_input_was_keyboard() || text.is_empty() {
                return;
            }
            self.clock.cancel();
            self.active_trigger = Some(trigger.clone());
            self.focus_trigger = Some(trigger);
            self.active_group = group;
            self.text = text;
            self.bounds = bounds;
            self.placement = placement;
            self.open = true;
            self.start_fade(1.0, LABEL_ENTER_MS, now);
            cx.notify();
        } else if self.focus_trigger.as_ref() == Some(&trigger) {
            self.focus_trigger = None;
            if self.active_trigger.as_ref() == Some(&trigger) {
                self.clock.cancel();
                self.active_trigger = None;
                if self.open {
                    self.open = false;
                    self.start_fade(0.0, LABEL_EXIT_MS, now);
                    cx.notify();
                }
            }
        }
    }

    fn on_long_press_start(
        &mut self,
        trigger: GlobalElementId,
        group: SharedString,
        text: SharedString,
        bounds: Bounds<Pixels>,
        placement: Option<Placement>,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() {
            return;
        }
        let now = Instant::now();
        self.clock.cancel();
        self.active_trigger = Some(trigger.clone());
        self.long_press_trigger = Some(trigger);
        self.active_group = group;
        self.text = text;
        self.bounds = bounds;
        self.placement = placement;
        self.open = true;
        self.start_fade(1.0, LABEL_ENTER_MS, now);
        cx.notify();
    }

    fn on_long_press_end(&mut self, trigger: &GlobalElementId, cx: &mut Context<Self>) {
        if self.long_press_trigger.as_ref() != Some(trigger) {
            return;
        }
        self.long_press_trigger = None;
        self.clock.cancel();
        self.active_trigger = None;
        if self.open {
            self.open = false;
            self.start_fade(0.0, LABEL_EXIT_MS, Instant::now());
            cx.notify();
        }
    }

    fn hide_immediate(&mut self, cx: &mut Context<Self>) {
        self.clock.cancel();
        let changed = self.open || self.opacity > 0.0 || self.fade.is_some();
        self.open = false;
        self.active_trigger = None;
        self.focus_trigger = None;
        self.long_press_trigger = None;
        self.hovered_stack.clear();
        self.opacity = 0.0;
        self.fade = None;
        if changed {
            cx.notify();
        }
    }

    fn hide_soft(&mut self, cx: &mut Context<Self>) {
        self.clock.cancel();
        self.active_trigger = None;
        self.focus_trigger = None;
        self.long_press_trigger = None;
        self.hovered_stack.clear();
        if self.open {
            self.open = false;
            self.start_fade(0.0, LABEL_EXIT_MS, Instant::now());
            cx.notify();
        }
    }
}

struct FolioTooltipPlugin {
    host: Entity<FolioTooltipHost>,
}

impl FolioTooltipPlugin {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let host = cx.new(|_| FolioTooltipHost::new());
        let window_id = window.window_handle().window_id();
        if !cx.has_global::<FolioTooltipRegistry>() {
            cx.set_global(FolioTooltipRegistry::default());
        }
        cx.global_mut::<FolioTooltipRegistry>()
            .hosts
            .insert(window_id, host.downgrade());
        cx.observe(&host, |_, _, cx| cx.notify()).detach();
        Self { host }
    }
}

impl RootPlugin for FolioTooltipPlugin {
    fn has_open_layers(&self, cx: &App) -> bool {
        self.host.read(cx).has_visible()
    }
}

impl Render for FolioTooltipPlugin {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let (visible, opacity, animating, text, bounds, placement, placeholder) =
            self.host.update(cx, |host, cx| {
                let (opacity, animating) = host.current_opacity(now);
                let visible = host.open || opacity > 0.001;
                let placeholder = if visible {
                    Some(
                        host.native_placeholder
                            .get_or_insert_with(|| cx.new(|_| EmptyView).into())
                            .clone(),
                    )
                } else {
                    None
                };
                (
                    visible,
                    opacity,
                    animating,
                    host.text.clone(),
                    host.bounds,
                    host.placement,
                    placeholder,
                )
            });

        if animating {
            window.request_animation_frame();
        }

        // Window-level listeners: scroll/Escape dismissal, stale-hover pruning, and Ctrl instant flush.
        let host_scroll = self.host.downgrade();
        let host_escape = self.host.downgrade();
        let host_move = self.host.downgrade();
        let host_mods = self.host.downgrade();
        let watcher = canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let host_scroll = host_scroll.clone();
                window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture
                        && let Some(host) = host_scroll.upgrade()
                    {
                        host.update(cx, |h, cx| h.hide_soft(cx));
                    }
                });
                let host_move = host_move.clone();
                window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && let Some(host) = host_move.upgrade()
                    {
                        host.update(cx, |h, cx| h.prune_stale_hovered(window, cx));
                    }
                });
                let host_escape = host_escape.clone();
                window.on_key_event(move |event: &KeyDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture
                        && event.keystroke.key == "escape"
                        && let Some(host) = host_escape.upgrade()
                    {
                        host.update(cx, |h, cx| h.hide_soft(cx));
                    }
                });
                let host_mods = host_mods.clone();
                window.on_key_event(move |event: &ModifiersChangedEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture
                        && is_instant_hover_modifier(event.modifiers)
                        && let Some(host) = host_mods.upgrade()
                    {
                        host.update(cx, |h, cx| h.flush_pending_instant(window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0();

        if !visible {
            return div().child(watcher).into_any_element();
        }

        let (bg, fg, border, shadow, font_family) =
            if let Some(t) = cx.try_global::<FolioTooltipTheme>() {
                (
                    t.bg,
                    t.fg,
                    t.border,
                    t.shadow.clone(),
                    t.font_family
                        .clone()
                        .unwrap_or_else(|| cx.theme().font_family.clone()),
                )
            } else {
                let t = cx.theme();
                (
                    t.popover,
                    t.popover_foreground,
                    t.border,
                    Vec::new(),
                    t.font_family.clone(),
                )
            };

        let mut popup = div()
            .id("folio-tooltip-popup")
            .role(Role::Tooltip)
            .font_family(font_family)
            .text_size(px(11.5))
            .line_height(px(16.))
            .rounded(RADIUS.control)
            .px(SPACING.inline)
            .py(SPACING.inline_tight)
            .bg(bg)
            .text_color(fg)
            .border_1()
            .border_color(border)
            .opacity(opacity.clamp(0.0, 1.0))
            .child(text);
        if !shadow.is_empty() {
            popup = popup.shadow(shadow);
        } else {
            popup = popup.shadow_md();
        }

        let mut positioner = TooltipPositioner::new(bounds).offset(px(6.));
        if let Some(placement) = placement {
            positioner = positioner.placement(placement);
        }

        let mut layer = div().child(positioner.child(popup));
        if let Some(placeholder) = placeholder {
            layer = layer.child(canvas(
                move |_, window, _| {
                    window.set_tooltip(AnyTooltip {
                        view: placeholder,
                        mouse_position: window.mouse_position(),
                        check_visible_and_update: Rc::new(|_, _, _| true),
                    });
                },
                |_, _, _, _| {},
            ));
        }

        div()
            .child(watcher)
            .child(deferred(layer).with_priority(FOLIO_TOOLTIP_PRIORITY))
            .into_any_element()
    }
}

#[derive(Default)]
struct TriggerElementState {
    was_hovered: Rc<Cell<bool>>,
    was_focused: Cell<bool>,
}

/// Fluent extension adding Folio's unified grouped tooltip behavior to any
/// stateful element (`div().id(...)`, controls, rows, tabs, etc.).
pub trait FolioTooltipExt: StatefulInteractiveElement + ParentElement + Sized {
    /// Attach a grouped tooltip label (320 ms open, 0 ms leave hide, 300 ms group warm window).
    /// Pass `""` for `group` when the trigger is standalone and should never warm-share.
    fn folio_tooltip(
        self,
        group: impl Into<SharedString>,
        text: impl Into<SharedString>,
    ) -> Self {
        self.folio_tooltip_opts(group.into(), text.into(), None, None, None)
    }

    /// Attach a grouped tooltip label with an explicit preferred placement.
    fn folio_tooltip_at(
        self,
        group: impl Into<SharedString>,
        text: impl Into<SharedString>,
        placement: Placement,
    ) -> Self {
        self.folio_tooltip_opts(group.into(), text.into(), Some(placement), None, None)
    }

    /// Attach a grouped tooltip label that also shows immediately when `focus` receives
    /// keyboard focus.
    fn folio_tooltip_focus(
        self,
        group: impl Into<SharedString>,
        text: impl Into<SharedString>,
        focus: &FocusHandle,
    ) -> Self {
        self.folio_tooltip_opts(group.into(), text.into(), None, Some(focus.clone()), None)
    }

    /// Attach a grouped tooltip label gated by a pixel-accurate [`TruncationProbe`]
    /// populated via [`measure_text_truncation`].
    fn folio_tooltip_when(
        self,
        group: impl Into<SharedString>,
        text: impl Into<SharedString>,
        probe: TruncationProbe,
    ) -> Self {
        self.folio_tooltip_opts(group.into(), text.into(), None, None, Some(probe))
    }

    /// Internal unified attachment helper using an isolated child `Hitbox` so it
    /// never collides with the host element's own `.on_hover(...)` listener.
    fn folio_tooltip_opts(
        self,
        group: SharedString,
        text: SharedString,
        placement: Option<Placement>,
        focus: Option<FocusHandle>,
        gate: Option<TruncationProbe>,
    ) -> Self {
        let group_prepaint = group.clone();
        let text_prepaint = text.clone();
        let gate_paint = gate;

        self.child(
            canvas(
                move |bounds, window, cx| {
                    let id = window
                        .with_global_id("folio-tooltip-trigger".into(), |id, _| id.clone());
                    let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                    let now_focused = focus.as_ref().is_some_and(|f| f.is_focused(window));
                    let (was_hovered, focus_changed) = window.with_element_state(
                        &id,
                        |state: Option<TriggerElementState>, _| {
                            let state = state.unwrap_or_default();
                            let prev_focused = state.was_focused.replace(now_focused);
                            ((state.was_hovered.clone(), prev_focused != now_focused), state)
                        },
                    );
                    if let Some(host) = host_for_window(window, cx) {
                        host.update(cx, |host, _| {
                            host.sync_trigger_geometry(&id, &text_prepaint, bounds, &hitbox);
                        });
                        if focus_changed {
                            let focus_id = id.clone();
                            let focus_group = group_prepaint.clone();
                            let focus_text = text_prepaint.clone();
                            let host_weak = host.downgrade();
                            window.on_next_frame(move |window, cx| {
                                if let Some(host) = host_weak.upgrade() {
                                    host.update(cx, |host, cx| {
                                        host.on_focus(
                                            focus_id,
                                            focus_group,
                                            focus_text,
                                            bounds,
                                            placement,
                                            now_focused,
                                            window,
                                            cx,
                                        );
                                    });
                                }
                            });
                        }
                    }
                    (id, hitbox, was_hovered)
                },
                move |bounds, (id, hitbox, was_hovered), window, cx| {
                    let is_enabled = |gate: &Option<TruncationProbe>, window: &Window| {
                        gate.as_ref()
                            .is_none_or(|probe| probe.is_enabled_in(window))
                    };

                    // Stationary-mouse sync (e.g. list scrolls or layout shifts under pointer).
                    let currently_hovered = !cx.has_active_drag()
                        && hitbox.is_hovered(window)
                        && is_enabled(&gate_paint, window);
                    if currently_hovered != was_hovered.get() {
                        was_hovered.set(currently_hovered);
                        let entry = HoveredTrigger {
                            id: id.clone(),
                            group: group.clone(),
                            text: text.clone(),
                            bounds,
                            placement,
                            hitbox: hitbox.clone(),
                        };
                        window.defer(cx, move |window, cx| {
                            if let Some(host) = host_for_window(window, cx) {
                                host.update(cx, |host, cx| {
                                    host.on_hover(entry, currently_hovered, window, cx);
                                });
                            }
                        });
                    }

                    // Pointer move transitions (cached & replayed by GPUI across clean frames).
                    let move_id = id.clone();
                    let move_group = group.clone();
                    let move_text = text.clone();
                    let move_hitbox = hitbox.clone();
                    let move_was_hovered = was_hovered.clone();
                    let move_gate = gate_paint.clone();
                    window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        let now_hovered = !cx.has_active_drag()
                            && move_hitbox.is_hovered(window)
                            && is_enabled(&move_gate, window);
                        if now_hovered != move_was_hovered.get() {
                            move_was_hovered.set(now_hovered);
                            if let Some(host) = host_for_window(window, cx) {
                                let entry = HoveredTrigger {
                                    id: move_id.clone(),
                                    group: move_group.clone(),
                                    text: move_text.clone(),
                                    bounds,
                                    placement,
                                    hitbox: move_hitbox.clone(),
                                };
                                host.update(cx, |host, cx| {
                                    host.on_hover(entry, now_hovered, window, cx);
                                });
                            }
                        }
                    });

                    // Press suppresses tooltip until pointer leaves this trigger.
                    let down_id = id.clone();
                    let down_hitbox = hitbox.clone();
                    window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture
                            && down_hitbox.is_hovered(window)
                            && let Some(host) = host_for_window(window, cx)
                        {
                            host.update(cx, |host, cx| host.on_press(down_id.clone(), cx));
                        }
                    });

                    // Touch long-press support.
                    let lp_id = id;
                    let lp_group = group;
                    let lp_text = text;
                    let lp_hitbox = hitbox;
                    let lp_gate = gate_paint;
                    window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        match event.phase {
                            TouchPhase::Started
                                if lp_hitbox.is_hovered_at(event.position, window)
                                    && is_enabled(&lp_gate, window) =>
                            {
                                if let Some(host) = host_for_window(window, cx) {
                                    host.update(cx, |host, cx| {
                                        host.on_long_press_start(
                                            lp_id.clone(),
                                            lp_group.clone(),
                                            lp_text.clone(),
                                            bounds,
                                            placement,
                                            cx,
                                        );
                                    });
                                }
                            }
                            TouchPhase::Ended | TouchPhase::Cancelled => {
                                if let Some(host) = host_for_window(window, cx) {
                                    host.update(cx, |host, cx| {
                                        host.on_long_press_end(&lp_id, cx);
                                    });
                                }
                            }
                            _ => {}
                        }
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }
}

impl<E: StatefulInteractiveElement + ParentElement> FolioTooltipExt for E {}

/// Wrap any `IntoElement` (such as a `gpui_kit::component::button::Button`) in a
/// layout-neutral tooltip host so it shares the same grouped tooltip lifecycle as
/// stateful `div` triggers without invoking `gpui-kit`'s 300 ms lingering tooltip.
pub fn with_folio_tooltip(
    id: impl Into<ElementId>,
    group: impl Into<SharedString>,
    text: impl Into<SharedString>,
    child: impl IntoElement,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .folio_tooltip(group, text)
        .child(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fade_state_eases_in_and_exits_linearly() {
        let start = Instant::now();
        let enter = FadeState {
            from: 0.0,
            to: 1.0,
            started: start,
            duration: Duration::from_millis(LABEL_ENTER_MS as u64),
        };
        let (mid_in, active_in) = enter.sample(start + Duration::from_millis((LABEL_ENTER_MS / 2) as u64));
        assert!(active_in);
        assert!(mid_in > 0.7);
        let (end_in, done_in) = enter.sample(start + Duration::from_millis(LABEL_ENTER_MS as u64));
        assert!(!done_in);
        assert_eq!(end_in, 1.0);

        let exit = FadeState {
            from: 1.0,
            to: 0.0,
            started: start,
            duration: Duration::from_millis(LABEL_EXIT_MS as u64),
        };
        let (mid_out, active_out) = exit.sample(start + Duration::from_millis((LABEL_EXIT_MS / 2) as u64));
        assert!(active_out);
        assert!((mid_out - 0.5).abs() < 0.02);
        let (end_out, done_out) = exit.sample(start + Duration::from_millis(LABEL_EXIT_MS as u64));
        assert!(!done_out);
        assert_eq!(end_out, 0.0);
    }

    #[test]
    fn truncation_probe_tracks_overflow_and_fallback() {
        let probe = TruncationProbe::new();
        assert!(!probe.is_enabled());
        probe.set_truncated(true);
        assert!(probe.is_enabled());
        probe.set_truncated(false);
        assert!(!probe.is_enabled());

        let always = TruncationProbe::with_fallback(true);
        assert!(always.is_enabled());
        always.set_truncated(false);
        assert!(always.is_enabled());
    }
}
