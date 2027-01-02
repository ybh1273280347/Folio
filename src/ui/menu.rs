//! Folio native context and dropdown menus.
//!
//! Replaces `gpui-component`'s default `PopupMenu` with a compact, paper-chrome
//! menu supporting Lucide icons, danger semantics, hairline dividers, section labels,
//! keyboard navigation, action dispatch with focus restoration, and edge-snapped anchoring.
use std::{
    cell::{Cell, LazyCell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
};

static OPEN_CONTEXT_MENUS: AtomicUsize = AtomicUsize::new(0);

pub fn has_open_context_menu() -> bool {
    OPEN_CONTEXT_MENUS.load(Ordering::Relaxed) > 0
}

use gpui_kit::{
    assets::IconName,
    base::{Selectable, StyledExt},
    component::{kbd::Kbd, popover::Popover},
    prelude::FluentBuilder,
    *,
};
use super::{
    RevealAnchor, RevealOrigin, SPACING, motion, origin_reveal, sample_presence,
};

const CONTEXT: &str = "FolioMenu";

gpui_kit::actions!(
    folio_menu,
    [
        SelectUp,
        SelectDown,
        OpenSubmenu,
        CloseSubmenu,
        Confirm,
        Dismiss
    ]
);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectUp, Some(CONTEXT)),
        KeyBinding::new("down", SelectDown, Some(CONTEXT)),
        KeyBinding::new("right", OpenSubmenu, Some(CONTEXT)),
        KeyBinding::new("left", CloseSubmenu, Some(CONTEXT)),
        KeyBinding::new("enter", Confirm, Some(CONTEXT)),
        KeyBinding::new("escape", Dismiss, Some(CONTEXT)),
    ]);
}

pub enum FolioMenuItem {
    Separator,
    Label(SharedString),
    Action(FolioMenuEntry),
}

pub struct FolioSubmenu {
    items: Vec<FolioMenuItem>,
    min_width: Pixels,
}

impl FluentBuilder for FolioSubmenu {}

impl FolioSubmenu {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            min_width: px(164.),
        }
    }

    pub fn min_w(mut self, width: Pixels) -> Self {
        self.min_width = width;
        self
    }

    pub fn item(mut self, item: FolioMenuItem) -> Self {
        self.items.push(item);
        self
    }

    pub fn separator(mut self) -> Self {
        if !self.items.is_empty() && !matches!(self.items.last(), Some(FolioMenuItem::Separator)) {
            self.items.push(FolioMenuItem::Separator);
        }
        self
    }

    #[allow(dead_code)]
    pub fn label(mut self, text: impl Into<SharedString>) -> Self {
        self.items.push(FolioMenuItem::Label(text.into()));
        self
    }
}

pub struct FolioMenuEntry {
    label: SharedString,
    icon: Option<IconName>,
    custom_icon: Option<Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>>,
    shortcut: Option<SharedString>,
    checked: bool,
    keep_open: bool,
    disabled: bool,
    danger: bool,
    action: Option<Box<dyn Action>>,
    on_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>>,
    submenu: Option<LazyCell<FolioSubmenu, Box<dyn FnOnce() -> FolioSubmenu>>>,
}

impl FolioMenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self::Action(FolioMenuEntry {
            label: label.into(),
            icon: None,
            custom_icon: None,
            shortcut: None,
            checked: false,
            keep_open: false,
            disabled: false,
            danger: false,
            action: None,
            on_click: None,
            submenu: None,
        })
    }

    pub fn submenu(
        label: impl Into<SharedString>,
        build: impl FnOnce(FolioSubmenu) -> FolioSubmenu + 'static,
    ) -> Self {
        // Defer system lookups until the submenu is first shown.
        let build: Box<dyn FnOnce() -> FolioSubmenu> = Box::new(move || build(FolioSubmenu::new()));
        Self::Action(FolioMenuEntry {
            label: label.into(),
            icon: None,
            custom_icon: None,
            shortcut: None,
            checked: false,
            keep_open: false,
            disabled: false,
            danger: false,
            action: None,
            on_click: None,
            submenu: Some(LazyCell::new(build)),
        })
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        if let Self::Action(entry) = &mut self {
            entry.icon = Some(icon);
        }
        self
    }

    pub fn custom_icon<E: IntoElement>(
        mut self,
        render: impl Fn(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        if let Self::Action(entry) = &mut self {
            entry.custom_icon = Some(Rc::new(move |w, cx| render(w, cx).into_any_element()));
        }
        self
    }

    pub fn shortcut(mut self, text: impl Into<SharedString>) -> Self {
        if let Self::Action(entry) = &mut self {
            entry.shortcut = Some(text.into());
        }
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        if let Self::Action(entry) = &mut self {
            entry.checked = checked;
        }
        self
    }

    /// Keep the menu open after activation and toggle its checkmark in place (for multi-select menus).
    pub fn keep_open(mut self, keep_open: bool) -> Self {
        if let Self::Action(entry) = &mut self {
            entry.keep_open = keep_open;
        }
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        if let Self::Action(entry) = &mut self {
            entry.disabled = disabled;
        }
        self
    }

    pub fn danger(mut self) -> Self {
        if let Self::Action(entry) = &mut self {
            entry.danger = true;
        }
        self
    }

    #[allow(dead_code)]
    pub fn action(mut self, action: Box<dyn Action>) -> Self {
        if let Self::Action(entry) = &mut self {
            entry.action = Some(action);
        }
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        if let Self::Action(entry) = &mut self {
            entry.on_click = Some(Rc::new(handler));
        }
        self
    }

    fn is_clickable(&self) -> bool {
        matches!(self, Self::Action(entry) if !entry.disabled)
    }

    fn has_icon(&self) -> bool {
        matches!(self, Self::Action(entry) if entry.icon.is_some() || entry.custom_icon.is_some())
    }

    fn submenu_ref(&self) -> Option<&FolioSubmenu> {
        match self {
            Self::Action(entry) => entry.submenu.as_deref(),
            _ => None,
        }
    }

    fn submenu_mut(&mut self) -> Option<&mut FolioSubmenu> {
        match self {
            Self::Action(entry) => entry.submenu.as_deref_mut(),
            _ => None,
        }
    }
}

pub struct FolioMenu {
    focus_handle: FocusHandle,
    items: Vec<FolioMenuItem>,
    selected_index: Option<usize>,
    open_submenu: Option<usize>,
    submenu_render_ix: Option<usize>,
    submenu_pending: Option<usize>,
    submenu_selected_index: Option<usize>,
    submenu_hovered: bool,
    submenu_trigger_hovered: Option<usize>,
    submenu_clock: super::HoverIntentClock,
    submenu_safe_triangle: Option<super::SafeTriangle>,
    submenu_presence: super::MotionPresence,
    pointer_velocity: super::PointerVelocityTracker,
    last_pointer: Option<Point<Pixels>>,
    card_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    submenu_row_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    submenu_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    min_width: Pixels,
    max_height: Option<Pixels>,
    compact: bool,
    action_context: Option<FocusHandle>,
    trigger_focus: Option<FocusHandle>,
    previous_focus: Option<FocusHandle>,
    scroll_handle: ScrollHandle,
    open: bool,
    presence: crate::ui::MotionPresence,
    motion_anchor: RevealAnchor,
    motion_origin: Option<Point<Pixels>>,
}

impl FluentBuilder for FolioMenu {}

impl EventEmitter<DismissEvent> for FolioMenu {}

impl Focusable for FolioMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl FolioMenu {
    pub fn new(cx: &mut App) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            items: Vec::new(),
            selected_index: None,
            open_submenu: None,
            submenu_render_ix: None,
            submenu_pending: None,
            submenu_selected_index: None,
            submenu_hovered: false,
            submenu_trigger_hovered: None,
            submenu_clock: super::HoverIntentClock::new(),
            submenu_safe_triangle: None,
            submenu_presence: super::MotionPresence::default(),
            pointer_velocity: super::PointerVelocityTracker::new(),
            last_pointer: None,
            card_bounds: Rc::new(Cell::new(None)),
            submenu_row_bounds: Rc::new(RefCell::new(HashMap::new())),
            submenu_bounds: Rc::new(Cell::new(None)),
            min_width: px(164.),
            max_height: None,
            compact: false,
            action_context: None,
            trigger_focus: None,
            previous_focus: None,
            scroll_handle: ScrollHandle::new(),
            open: true,
            presence: crate::ui::MotionPresence::default(),
            motion_anchor: RevealAnchor::TopLeft,
            motion_origin: None,
        }
    }

    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.open == open {
            return;
        }
        self.open = open;
        if !open {
            self.clear_submenu_state();
        }
        if cx.reduce_motion() {
            self.presence.snap(open);
        }
        cx.notify();
    }

    fn clear_submenu_state(&mut self) {
        self.open_submenu = None;
        self.submenu_render_ix = None;
        self.submenu_pending = None;
        self.submenu_selected_index = None;
        self.submenu_hovered = false;
        self.submenu_trigger_hovered = None;
        self.submenu_clock.cancel();
        self.submenu_safe_triangle = None;
        self.submenu_presence.snap(false);
        self.submenu_bounds.set(None);
    }

    fn open_submenu_now(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.submenu_pending = None;
        self.submenu_safe_triangle = None;
        self.submenu_clock.cancel();
        let changed = self.selected_index != Some(ix) || self.open_submenu != Some(ix);
        self.selected_index = Some(ix);
        if self.open_submenu != Some(ix) {
            self.open_submenu = Some(ix);
            self.submenu_render_ix = Some(ix);
            self.submenu_selected_index = None;
            self.submenu_hovered = false;
            self.submenu_bounds.set(None);
        }
        if changed {
            cx.notify();
        }
    }

    fn schedule_submenu_open(&mut self, ix: usize, delay_ms: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.submenu_pending = Some(ix);
        self.submenu_clock.arm(|token| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(delay_ms))
                    .await;
                let _ = this.update_in(cx, |menu, window, cx| {
                    if !menu.submenu_clock.is_current(token)
                        || menu.submenu_pending != Some(ix)
                        || menu.submenu_trigger_hovered != Some(ix)
                    {
                        return;
                    }
                    // When switching from an already-open submenu, require pointer slowdown.
                    if menu.open_submenu.is_some()
                        && menu.pointer_velocity.is_fast(std::time::Instant::now())
                    {
                        menu.schedule_submenu_open(ix, folio_ui::SWAP_SLOW_DWELL_MS, window, cx);
                        return;
                    }
                    menu.open_submenu_now(ix, cx);
                });
            })
        });
    }

    fn schedule_submenu_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submenu_clock.arm(|token| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(
                        folio_ui::SUBMENU_LEAVE_GRACE_MS,
                    ))
                    .await;
                let _ = this.update_in(cx, |menu, window, cx| {
                    if !menu.submenu_clock.is_current(token) {
                        return;
                    }
                    let trigger_still_hovered = menu.open_submenu.is_some()
                        && menu.submenu_trigger_hovered == menu.open_submenu;
                    if menu.submenu_hovered || trigger_still_hovered {
                        return;
                    }
                    let now = std::time::Instant::now();
                    let still_protected = menu.submenu_safe_triangle.is_some_and(|tri| {
                        menu.last_pointer.is_some_and(|pos| {
                            tri.protects(pos, menu.pointer_velocity.last_position())
                        })
                    }) && menu.pointer_velocity.is_fast(now);
                    if still_protected {
                        menu.submenu_safe_triangle = None;
                        menu.schedule_submenu_close(window, cx);
                        return;
                    }
                    menu.submenu_safe_triangle = None;
                    if let Some(next_ix) = menu.submenu_trigger_hovered
                        && menu.open_submenu != Some(next_ix)
                    {
                        menu.open_submenu_now(next_ix, cx);
                        return;
                    }
                    if let Some(closed_ix) = menu.open_submenu.take() {
                        menu.submenu_selected_index = None;
                        if menu.selected_index == Some(closed_ix) {
                            menu.selected_index = None;
                        }
                        cx.notify();
                    }
                });
            })
        });
    }

    pub fn motion_visible(&self) -> bool {
        self.presence.should_render(self.open)
    }

    pub fn set_motion_origin(&mut self, origin: Point<Pixels>) {
        self.motion_origin = Some(origin);
    }

    pub fn set_motion_anchor(&mut self, anchor: RevealAnchor) {
        self.motion_anchor = anchor;
    }

    pub fn build(
        window: &mut Window,
        cx: &mut App,
        f: impl FnOnce(Self, &mut Window, &mut Context<Self>) -> Self,
    ) -> Entity<Self> {
        cx.new(|cx| f(Self::new(cx), window, cx))
    }

    pub fn min_w(mut self, width: Pixels) -> Self {
        self.min_width = width;
        self
    }

    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    pub fn item(mut self, item: FolioMenuItem) -> Self {
        self.items.push(item);
        self
    }

    pub fn separator(mut self) -> Self {
        if !self.items.is_empty() && !matches!(self.items.last(), Some(FolioMenuItem::Separator)) {
            self.items.push(FolioMenuItem::Separator);
        }
        self
    }

    pub fn label(mut self, text: impl Into<SharedString>) -> Self {
        self.items.push(FolioMenuItem::Label(text.into()));
        self
    }

    #[allow(dead_code)]
    pub fn action_item(
        self,
        label: impl Into<SharedString>,
        icon: Option<IconName>,
        action: Box<dyn Action>,
    ) -> Self {
        let mut item = FolioMenuItem::new(label).action(action);
        if let Some(icon) = icon {
            item = item.icon(icon);
        }
        self.item(item)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(crate) fn set_focus_handles(
        &mut self,
        action_context: Option<FocusHandle>,
        trigger_focus: Option<FocusHandle>,
        previous_focus: Option<FocusHandle>,
    ) {
        self.action_context = action_context;
        self.trigger_focus = trigger_focus;
        self.previous_focus = previous_focus;
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        if let Some(previous) = self.previous_focus.take() {
            previous.focus(window, cx);
        }
        cx.emit(DismissEvent);
    }

    fn on_mouse_down_out(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.open {
            return;
        }
        if self.open_submenu.is_some()
            && self
                .submenu_bounds
                .get()
                .is_some_and(|bounds| bounds.contains(&event.position))
        {
            return;
        }
        self.dismiss(&Dismiss, window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        cx.stop_propagation();
        if let Some(parent_ix) = self.open_submenu
            && let Some(sub) = self.items.get(parent_ix).and_then(FolioMenuItem::submenu_ref)
        {
            let prev = prev_clickable_index(&sub.items, self.submenu_selected_index);
            if self.submenu_selected_index != prev {
                self.submenu_selected_index = prev;
                cx.notify();
            }
            return;
        }
        let prev = prev_clickable_index(&self.items, self.selected_index);
        if self.selected_index != prev {
            self.selected_index = prev;
            cx.notify();
        }
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        cx.stop_propagation();
        if let Some(parent_ix) = self.open_submenu
            && let Some(sub) = self.items.get(parent_ix).and_then(FolioMenuItem::submenu_ref)
        {
            let next = next_clickable_index(&sub.items, self.submenu_selected_index);
            if self.submenu_selected_index != next {
                self.submenu_selected_index = next;
                cx.notify();
            }
            return;
        }
        let next = next_clickable_index(&self.items, self.selected_index);
        if self.selected_index != next {
            self.selected_index = next;
            cx.notify();
        }
    }

    fn open_submenu_action(&mut self, _: &OpenSubmenu, _: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        cx.stop_propagation();
        let Some(ix) = self.selected_index else {
            return;
        };
        let Some(sub) = self.items.get(ix).and_then(FolioMenuItem::submenu_ref) else {
            return;
        };
        if self.items.get(ix).is_some_and(|item| !item.is_clickable()) {
            return;
        }
        self.open_submenu = Some(ix);
        self.submenu_render_ix = Some(ix);
        self.submenu_selected_index = next_clickable_index(&sub.items, None);
        self.submenu_safe_triangle = None;
        self.submenu_clock.cancel();
        cx.notify();
    }

    fn close_submenu_action(&mut self, _: &CloseSubmenu, _: &mut Window, cx: &mut Context<Self>) {
        if !self.open || self.open_submenu.is_none() {
            return;
        }
        cx.stop_propagation();
        self.open_submenu = None;
        self.submenu_selected_index = None;
        self.submenu_hovered = false;
        self.submenu_safe_triangle = None;
        self.submenu_clock.cancel();
        cx.notify();
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        cx.stop_propagation();
        if let Some(parent_ix) = self.open_submenu {
            if let Some(sub_ix) = self.submenu_selected_index {
                self.activate_submenu(parent_ix, sub_ix, &ClickEvent::default(), window, cx);
            }
            return;
        }
        if let Some(ix) = self.selected_index {
            self.activate(ix, &ClickEvent::default(), window, cx);
        }
    }

    fn activate(&mut self, ix: usize, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        let Some(FolioMenuItem::Action(entry)) = self.items.get(ix) else {
            return;
        };
        if entry.disabled {
            return;
        }
        if let Some(sub) = &entry.submenu {
            self.selected_index = Some(ix);
            self.open_submenu = Some(ix);
            self.submenu_render_ix = Some(ix);
            self.submenu_safe_triangle = None;
            self.submenu_clock.cancel();
            if window.last_input_was_keyboard() {
                self.submenu_selected_index = next_clickable_index(&sub.items, None);
            }
            cx.notify();
            return;
        }
        let keep_open = entry.keep_open;
        let handler = entry.on_click.clone();
        let action = entry.action.as_ref().map(|a| a.boxed_clone());
        let restore_focus = self.action_context.clone().or_else(|| self.previous_focus.clone());

        if let Some(handler) = handler {
            if !keep_open {
                self.previous_focus = None;
            }
            handler(event, window, cx);
        } else if let Some(action) = action {
            if !keep_open {
                self.previous_focus = None;
            }
            if let Some(focus) = restore_focus {
                focus.focus(window, cx);
            }
            window.dispatch_action(action, cx);
        }
        if keep_open {
            if let Some(FolioMenuItem::Action(entry)) = self.items.get_mut(ix) {
                entry.checked = !entry.checked;
            }
            cx.notify();
            return;
        }
        cx.emit(DismissEvent);
    }

    fn activate_submenu(
        &mut self,
        parent_ix: usize,
        sub_ix: usize,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.open {
            return;
        }
        let Some(FolioMenuItem::Action(entry)) = self
            .items
            .get(parent_ix)
            .and_then(FolioMenuItem::submenu_ref)
            .and_then(|sub| sub.items.get(sub_ix))
        else {
            return;
        };
        if entry.disabled {
            return;
        }
        let keep_open = entry.keep_open;
        let handler = entry.on_click.clone();
        let action = entry.action.as_ref().map(|a| a.boxed_clone());
        let restore_focus = self.action_context.clone().or_else(|| self.previous_focus.clone());

        if let Some(handler) = handler {
            if !keep_open {
                self.previous_focus = None;
            }
            handler(event, window, cx);
        } else if let Some(action) = action {
            if !keep_open {
                self.previous_focus = None;
            }
            if let Some(focus) = restore_focus {
                focus.focus(window, cx);
            }
            window.dispatch_action(action, cx);
        }
        if keep_open {
            if let Some(FolioMenuItem::Action(entry)) = self
                .items
                .get_mut(parent_ix)
                .and_then(FolioMenuItem::submenu_mut)
                .and_then(|sub| sub.items.get_mut(sub_ix))
            {
                entry.checked = !entry.checked;
            }
            cx.notify();
            return;
        }
        cx.emit(DismissEvent);
    }
}

impl Render for FolioMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = crate::theme::palette();
        let font_family = gpui_kit::component::Theme::global(cx).font_family.clone();
        let has_icons = self.items.iter().any(FolioMenuItem::has_icon);
        let item_count = self.items.len();
        let max_h = self
            .max_height
            .unwrap_or_else(|| (window.viewport_size().height * 0.55).min(px(420.)));
        let scrollable = item_count > 14 || self.max_height.is_some();

        let text_color = gpui_kit::rgb(palette.text);
        let muted_color = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let danger_fg = gpui_kit::rgb(palette.danger);
        let danger_bg = palette.danger_surface();
        let accent_color = gpui_kit::rgb(palette.accent);
        let item_height = if self.compact { px(24.) } else { px(26.) };
        let item_font = if self.compact { px(11.5) } else { px(12.) };
        let shortcut_font = if self.compact { px(10.5) } else { px(11.) };
        let icon_size = if self.compact { px(12.5) } else { px(13.5) };
        let divider_color = palette.divider();

        let row_bounds_map = self.submenu_row_bounds.clone();
        let rendered_items = self
            .items
            .iter()
            .enumerate()
            .filter(|(ix, item)| !(*ix + 1 == item_count && matches!(item, FolioMenuItem::Separator)))
            .map(|(ix, item)| match item {
                FolioMenuItem::Separator => div()
                    .w_full()
                    .h(px(1.))
                    .my(SPACING.inline_tight)
                    .bg(divider_color)
                    .into_any_element(),
                FolioMenuItem::Label(text) => div()
                    .px(SPACING.inline)
                    .pt(SPACING.inline_tight)
                    .pb(SPACING.inline_tight)
                    .text_size(px(10.5))
                    .font_medium()
                    .text_color(muted_color)
                    .child(text.clone())
                    .into_any_element(),
                FolioMenuItem::Action(entry) => {
                    let has_submenu = entry.submenu.is_some();
                    let selected = self.selected_index == Some(ix) || self.open_submenu == Some(ix);
                    let disabled = entry.disabled;
                    let danger = entry.danger;
                    let checked = entry.checked;
                    let icon_el = if let Some(custom) = &entry.custom_icon {
                        Some(custom(window, cx))
                    } else if let Some(icon_name) = entry.icon {
                        Some(
                            super::icon(icon_name)
                                .size(icon_size)
                                .text_color(if disabled {
                                    muted_color
                                } else if danger {
                                    danger_fg
                                } else if selected {
                                    text_color
                                } else {
                                    muted_color
                                })
                                .into_any_element(),
                        )
                    } else {
                        None
                    };
                    let binding_el = if let Some(shortcut) = &entry.shortcut {
                        Some(
                            div()
                                .ml(SPACING.stack)
                                .flex_shrink_0()
                                .text_size(shortcut_font)
                                .text_color(muted_color)
                                .child(shortcut.clone())
                                .into_any_element(),
                        )
                    } else if let Some(action) = &entry.action {
                        let kbd = self
                            .trigger_focus
                            .as_ref()
                            .and_then(|handle| {
                                Kbd::binding_for_action_in(action.as_ref(), handle, window)
                            })
                            .or_else(|| Kbd::binding_for_action(action.as_ref(), None, window));
                        kbd.map(|kbd| {
                            div()
                                .ml(SPACING.stack)
                                .flex_shrink_0()
                                .text_size(shortcut_font)
                                .text_color(muted_color)
                                .child(kbd.appearance(false))
                                .into_any_element()
                        })
                    } else {
                        None
                    };
                    let row_bounds_map = row_bounds_map.clone();

                    div()
                        .id(("folio-menu-item", ix))
                        .relative()
                        .h(item_height)
                        .px(SPACING.inset_compact)
                        .rounded(super::RADIUS.control)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline)
                        .text_size(item_font)
                        .text_color(if disabled {
                            muted_color
                        } else if danger {
                            danger_fg
                        } else {
                            text_color
                        })
                        .when(selected && !disabled, |row| {
                            row.bg(if danger { danger_bg } else { hover_bg })
                        })
                        .when(!disabled, |row| {
                            row.cursor_pointer()
                                .on_hover(cx.listener(move |menu, hovered, window, cx| {
                                    let now = std::time::Instant::now();
                                    if *hovered {
                                        let protected = menu.open_submenu.is_some()
                                            && menu.submenu_safe_triangle.is_some_and(|tri| {
                                                menu.last_pointer.is_some_and(|pos| {
                                                    tri.protects(
                                                        pos,
                                                        menu.pointer_velocity.last_position(),
                                                    )
                                                })
                                            });
                                        if has_submenu {
                                            menu.submenu_trigger_hovered = Some(ix);
                                            if menu.open_submenu == Some(ix) {
                                                menu.submenu_safe_triangle = None;
                                                menu.submenu_clock.cancel();
                                                if menu.selected_index != Some(ix) {
                                                    menu.selected_index = Some(ix);
                                                    cx.notify();
                                                }
                                            } else if protected {
                                                // Moving diagonally toward an already-open submenu.
                                                return;
                                            } else {
                                                if menu.selected_index != Some(ix) {
                                                    menu.selected_index = Some(ix);
                                                    cx.notify();
                                                }
                                                if folio_ui::is_instant_hover_modifier(
                                                    window.modifiers(),
                                                ) {
                                                    menu.open_submenu_now(ix, cx);
                                                } else {
                                                    let delay = if menu.open_submenu.is_some() {
                                                        menu.pointer_velocity.swap_dwell_ms(now)
                                                    } else {
                                                        folio_ui::SUBMENU_OPEN_DELAY_MS
                                                    };
                                                    menu.schedule_submenu_open(ix, delay, window, cx);
                                                }
                                            }
                                        } else {
                                            menu.submenu_trigger_hovered = None;
                                            menu.submenu_pending = None;
                                            if protected {
                                                // Diagonal path from trigger row toward lower submenu items.
                                                return;
                                            }
                                            let changed = menu.selected_index != Some(ix);
                                            menu.selected_index = Some(ix);
                                            if menu.open_submenu.is_some() {
                                                menu.schedule_submenu_close(window, cx);
                                            } else {
                                                menu.submenu_clock.cancel();
                                            }
                                            if changed {
                                                cx.notify();
                                            }
                                        }
                                    } else if has_submenu {
                                        if menu.submenu_trigger_hovered == Some(ix) {
                                            menu.submenu_trigger_hovered = None;
                                        }
                                        if menu.submenu_pending == Some(ix) {
                                            menu.submenu_pending = None;
                                            if menu.open_submenu.is_none() {
                                                menu.submenu_clock.cancel();
                                            }
                                        }
                                        if menu.open_submenu == Some(ix) {
                                            // If hover-enter already fired for another submenu
                                            // trigger, preserve its pending open timer instead
                                            // of clobbering it with a close timer.
                                            let switched_to_other_trigger = menu
                                                .submenu_trigger_hovered
                                                .is_some_and(|other| other != ix);
                                            if !switched_to_other_trigger {
                                                if !menu.submenu_hovered
                                                    && let (Some(pos), Some(bounds)) = (
                                                        menu.last_pointer,
                                                        menu.submenu_bounds.get(),
                                                    )
                                                {
                                                    menu.submenu_safe_triangle =
                                                        super::SafeTriangle::from_panel(
                                                            pos, bounds, 12.0,
                                                        );
                                                }
                                                menu.schedule_submenu_close(window, cx);
                                            }
                                        } else if menu.selected_index == Some(ix)
                                            && !window.last_input_was_keyboard()
                                        {
                                            menu.selected_index = None;
                                            cx.notify();
                                        }
                                    } else if menu.selected_index == Some(ix)
                                        && !window.last_input_was_keyboard()
                                    {
                                        menu.selected_index = None;
                                        cx.notify();
                                    }
                                }))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |menu, event, window, cx| {
                                    cx.stop_propagation();
                                    window.prevent_default();
                                    menu.activate(ix, event, window, cx);
                                }))
                        })
                        .when(disabled, |row| row.opacity(0.5))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .when(has_icons, |left| {
                                    left.child(
                                        div()
                                            .w(px(14.))
                                            .h(px(14.))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .children(icon_el),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(entry.label.clone()),
                                ),
                        )
                        .when(checked || binding_el.is_some() || has_submenu, |row| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .children(binding_el)
                                    .when(checked, |right| {
                                        right.child(
                                            super::icon(IconName::Check)
                                                .size(px(12.5))
                                                .text_color(accent_color),
                                        )
                                    })
                                    .when(has_submenu, |right| {
                                        right.child(
                                            super::icon(IconName::ChevronRight)
                                                .size(px(12.5))
                                                .text_color(if disabled {
                                                    muted_color
                                                } else if selected {
                                                    text_color
                                                } else {
                                                    muted_color
                                                }),
                                        )
                                    }),
                            )
                        })
                        .when(has_submenu, |row| {
                            row.child(
                                canvas(
                                    move |bounds, _, _| {
                                        row_bounds_map.borrow_mut().insert(ix, bounds);
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                        })
                        .into_any_element()
                }
            });

        let list = div()
            .id("folio-menu-items")
            .p(SPACING.inline_tight)
            .min_w(self.min_width)
            .max_w(px(340.))
            .flex()
            .flex_col()
            .gap(SPACING.none)
            .when(scrollable, |el| {
                el.max_h(max_h)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
            })
            .children(rendered_items);

        let card_bounds_cell = self.card_bounds.clone();
        let card = div()
            .id("folio-menu")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .font_family(font_family.clone())
            .rounded(super::RADIUS.card)
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.popover_shadow())
            .text_color(text_color)
            .relative()
            .occlude()
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::open_submenu_action))
            .on_action(cx.listener(Self::close_submenu_action))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::dismiss))
            .on_mouse_down_out(cx.listener(Self::on_mouse_down_out))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(|menu, ev: &MouseMoveEvent, _, _| {
                menu.last_pointer = Some(ev.position);
                menu.pointer_velocity
                    .record(ev.position, std::time::Instant::now());
            }))
            .child(list)
            .when(scrollable, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(4.))
                        .bottom(px(4.))
                        .right(px(1.))
                        .child(super::scrollbar_vertical_popover(&self.scroll_handle)),
                )
            })
            .child(
                canvas(
                    move |bounds, _, _| {
                        card_bounds_cell.set(Some(bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child({
                let menu_weak = cx.entity().downgrade();
                folio_ui::on_instant_hover_press(move |_, cx| {
                    if let Some(menu) = menu_weak.upgrade() {
                        menu.update(cx, |menu, cx| {
                            if let Some(ix) = menu.submenu_pending
                                && menu.submenu_trigger_hovered == Some(ix)
                                && menu.open_submenu != Some(ix)
                            {
                                menu.open_submenu_now(ix, cx);
                            }
                        });
                    }
                })
            });

        let submenu_open = self.open && self.open_submenu.is_some();
        if let Some(ix) = self.open_submenu {
            self.submenu_render_ix = Some(ix);
        }
        let submenu_sample = if self.submenu_presence.should_render(submenu_open) {
            let s = sample_presence(&mut self.submenu_presence, submenu_open, motion::SUBMENU, window);
            if submenu_open || s.active || s.raw > 0.0 {
                Some(s)
            } else {
                self.submenu_render_ix = None;
                self.submenu_bounds.set(None);
                None
            }
        } else {
            self.submenu_render_ix = None;
            None
        };

        let submenu_el = if self.open
            && let Some(sub_sample) = submenu_sample
            && let Some(parent_ix) = self.open_submenu.or(self.submenu_render_ix)
            && let Some(sub) = self.items.get(parent_ix).and_then(FolioMenuItem::submenu_ref)
            && !sub.items.is_empty()
        {
            let sub_count = sub.items.len();
            let sub_has_icons = sub.items.iter().any(FolioMenuItem::has_icon);
            let sub_items = sub
                .items
                .iter()
                .enumerate()
                .filter(|(ix, item)| {
                    !(*ix + 1 == sub_count && matches!(item, FolioMenuItem::Separator))
                })
                .map(|(sub_ix, item)| match item {
                    FolioMenuItem::Separator => div()
                        .w_full()
                        .h(px(1.))
                        .my(SPACING.inline_tight)
                        .bg(divider_color)
                        .into_any_element(),
                    FolioMenuItem::Label(text) => div()
                        .px(SPACING.inline)
                        .pt(SPACING.inline_tight)
                        .pb(SPACING.inline_tight)
                        .text_size(px(10.5))
                        .font_medium()
                        .text_color(muted_color)
                        .child(text.clone())
                        .into_any_element(),
                    FolioMenuItem::Action(entry) => {
                        let selected = self.submenu_selected_index == Some(sub_ix);
                        let disabled = entry.disabled;
                        let danger = entry.danger;
                        let checked = entry.checked;
                        let icon_el = if let Some(custom) = &entry.custom_icon {
                            Some(custom(window, cx))
                        } else if let Some(icon_name) = entry.icon {
                            Some(
                                super::icon(icon_name)
                                    .size(icon_size)
                                    .text_color(if disabled {
                                        muted_color
                                    } else if danger {
                                        danger_fg
                                    } else if selected {
                                        text_color
                                    } else {
                                        muted_color
                                    })
                                    .into_any_element(),
                            )
                        } else {
                            None
                        };
                        let binding_el = entry.shortcut.as_ref().map(|shortcut| {
                            div()
                                .ml(SPACING.stack)
                                .flex_shrink_0()
                                .text_size(shortcut_font)
                                .text_color(muted_color)
                                .child(shortcut.clone())
                                .into_any_element()
                        });

                        div()
                            .id(("folio-submenu-item", parent_ix * 1024 + sub_ix))
                            .h(item_height)
                            .px(SPACING.inset_compact)
                            .rounded(super::RADIUS.control)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .text_size(item_font)
                            .text_color(if disabled {
                                muted_color
                            } else if danger {
                                danger_fg
                            } else {
                                text_color
                            })
                            .when(selected && !disabled, |row| {
                                row.bg(if danger { danger_bg } else { hover_bg })
                            })
                            .when(!disabled, |row| {
                                row.cursor_pointer()
                                    .on_hover(cx.listener(move |menu, hovered, window, cx| {
                                        if *hovered {
                                            if menu.submenu_selected_index != Some(sub_ix) {
                                                menu.submenu_selected_index = Some(sub_ix);
                                                cx.notify();
                                            }
                                        } else if menu.submenu_selected_index == Some(sub_ix)
                                            && !window.last_input_was_keyboard()
                                        {
                                            menu.submenu_selected_index = None;
                                            cx.notify();
                                        }
                                    }))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |menu, event, window, cx| {
                                        cx.stop_propagation();
                                        window.prevent_default();
                                        menu.activate_submenu(
                                            parent_ix, sub_ix, event, window, cx,
                                        );
                                    }))
                            })
                            .when(disabled, |row| row.opacity(0.5))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .when(sub_has_icons, |left| {
                                        left.child(
                                            div()
                                                .w(px(14.))
                                                .h(px(14.))
                                                .flex_shrink_0()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .children(icon_el),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(entry.label.clone()),
                                    ),
                            )
                            .when(checked || binding_el.is_some(), |row| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline_tight)
                                        .children(binding_el)
                                        .when(checked, |right| {
                                            right.child(
                                                super::icon(IconName::Check)
                                                    .size(px(12.5))
                                                    .text_color(accent_color),
                                            )
                                        }),
                                )
                            })
                            .into_any_element()
                    }
                });

            let sub_card = div()
                .id(("folio-submenu-card", parent_ix))
                .font_family(font_family)
                .p(SPACING.inline_tight)
                .min_w(sub.min_width)
                .max_w(px(300.))
                .rounded(super::RADIUS.card)
                .bg(palette.elevated_surface())
                .border_1()
                .border_color(palette.card_border())
                .shadow(palette.popover_shadow())
                .text_color(text_color)
                .flex()
                .flex_col()
                .gap(SPACING.none)
                .children(sub_items);

            let row_bounds = self.submenu_row_bounds.borrow().get(&parent_ix).copied();
            let placement = compute_submenu_placement(
                self.card_bounds.get(),
                row_bounds,
                sub.min_width,
                estimate_menu_height(&sub.items, self.compact),
                window.viewport_size(),
            );
            // Overlap the parent card's 4px padding + 1px border so the occluded hover
            // bridge touches the trigger row directly without any gap leaking to panels
            // behind the menu, while keeping a 2px visual separation between cards.
            let overlap = px(5.);
            let bridge = overlap + px(2.);
            let direction = if placement.fits_right {
                super::PopoverDirection::Right
            } else {
                super::PopoverDirection::Left
            };
            let submenu_bounds_cell = self.submenu_bounds.clone();

            Some(
                div()
                    .id(("folio-submenu-wrap", parent_ix))
                    .absolute()
                    .top(placement.top_offset)
                    .when(placement.fits_right, |el| el.left_full().ml(-overlap).pl(bridge))
                    .when(!placement.fits_right, |el| el.right_full().mr(-overlap).pr(bridge))
                    // Occlude at the outer bridge wrapper (not on `sub_card`), because in GPUI
                    // hit-testing runs child-to-parent and a child `.occlude()` blocks its own
                    // parent's `on_hover`.
                    .occlude()
                    .on_hover(cx.listener(move |menu, hovered, window, cx| {
                        menu.submenu_hovered = *hovered;
                        if *hovered {
                            menu.submenu_safe_triangle = None;
                            menu.submenu_clock.cancel();
                            if menu.selected_index != Some(parent_ix) {
                                menu.selected_index = Some(parent_ix);
                                cx.notify();
                            }
                        } else {
                            if !window.last_input_was_keyboard()
                                && menu.submenu_selected_index.is_some()
                            {
                                menu.submenu_selected_index = None;
                                cx.notify();
                            }
                            let switched_to_other_trigger = menu
                                .submenu_trigger_hovered
                                .is_some_and(|other| Some(other) != menu.open_submenu);
                            if !switched_to_other_trigger {
                                menu.schedule_submenu_close(window, cx);
                            }
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(super::popover_pose_motion(
                        sub_card,
                        direction,
                        4.0,
                        sub_sample,
                        cx.reduce_motion(),
                    ))
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                submenu_bounds_cell.set(Some(bounds));
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
        } else {
            None
        };

        if cx.reduce_motion() {
            self.presence.snap(self.open);
        }
        let sample = sample_presence(&mut self.presence, self.open, motion::POPOVER_REVEAL, window);
        let origin = self
            .motion_origin
            .map(RevealOrigin::Point)
            .unwrap_or(RevealOrigin::Anchor(self.motion_anchor));
        div()
            .relative()
            .child(origin_reveal(
                card.opacity(sample.opacity.clamp(0.0, 1.0)),
                origin,
                sample.geometry,
            ))
            .children(submenu_el)
            .into_any_element()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct SubmenuPlacement {
    fits_right: bool,
    top_offset: Pixels,
}

fn prev_clickable_index(items: &[FolioMenuItem], current: Option<usize>) -> Option<usize> {
    let current = current.unwrap_or(0);
    items
        .iter()
        .enumerate()
        .rev()
        .find(|(ix, item)| *ix < current && item.is_clickable())
        .or_else(|| {
            items
                .iter()
                .enumerate()
                .rev()
                .find(|(_, item)| item.is_clickable())
        })
        .map(|(ix, _)| ix)
}

fn next_clickable_index(items: &[FolioMenuItem], current: Option<usize>) -> Option<usize> {
    match current {
        None => items
            .iter()
            .enumerate()
            .find(|(_, item)| item.is_clickable())
            .map(|(ix, _)| ix),
        Some(current) => items
            .iter()
            .enumerate()
            .find(|(ix, item)| *ix > current && item.is_clickable())
            .or_else(|| {
                items
                    .iter()
                    .enumerate()
                    .find(|(_, item)| item.is_clickable())
            })
            .map(|(ix, _)| ix),
    }
}

fn estimate_menu_height(items: &[FolioMenuItem], compact: bool) -> Pixels {
    let item_h = if compact { px(24.) } else { px(26.) };
    items
        .iter()
        .map(|item| match item {
            FolioMenuItem::Separator => px(9.),
            FolioMenuItem::Label(_) => px(22.),
            FolioMenuItem::Action(_) => item_h,
        })
        .fold(px(8.), |acc, h| acc + h)
}

fn compute_submenu_placement(
    card_bounds: Option<Bounds<Pixels>>,
    row_bounds: Option<Bounds<Pixels>>,
    submenu_width: Pixels,
    submenu_height: Pixels,
    viewport: Size<Pixels>,
) -> SubmenuPlacement {
    let gap = px(2.);
    let margin = px(8.);
    let fits_right = card_bounds
        .map(|card| card.right() + gap + submenu_width <= viewport.width - margin)
        .unwrap_or(true);
    let top_offset = match (card_bounds, row_bounds) {
        (Some(card), Some(row)) => {
            let desired_top = row.top() - px(4.);
            let max_top = (viewport.height - submenu_height - margin).max(margin);
            let clamped_top = desired_top.min(max_top).max(margin);
            clamped_top - card.top()
        }
        _ => px(0.),
    };
    SubmenuPlacement {
        fits_right,
        top_offset,
    }
}

// ---------------------------------------------------------------------------
// Context menu attachment
// ---------------------------------------------------------------------------

type MenuBuilder = dyn Fn(FolioMenu, &mut Window, &mut Context<FolioMenu>) -> FolioMenu;

pub trait FolioContextMenuExt: InteractiveElement + ParentElement + Styled {
    #[track_caller]
    fn folio_context_menu(
        mut self,
        f: impl Fn(FolioMenu, &mut Window, &mut Context<FolioMenu>) -> FolioMenu + 'static,
    ) -> FolioContextMenu<Self>
    where
        Self: Sized,
    {
        let caller = std::panic::Location::caller();
        let id = self
            .interactivity()
            .element_id
            .clone()
            .map(|id| ElementId::Name(format!("folio-context-menu-{id:?}").into()))
            .unwrap_or_else(|| ElementId::CodeLocation(*caller));
        FolioContextMenu {
            id,
            element: Some(self),
            menu: Some(Rc::new(f)),
            _ignore_style: StyleRefinement::default(),
        }
    }
}

impl<E: InteractiveElement + ParentElement + Styled> FolioContextMenuExt for E {}

pub struct FolioContextMenu<E: ParentElement + Styled + Sized> {
    id: ElementId,
    element: Option<E>,
    menu: Option<Rc<MenuBuilder>>,
    _ignore_style: StyleRefinement,
}

impl<E: ParentElement + Styled> ParentElement for FolioContextMenu<E> {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        if let Some(element) = &mut self.element {
            element.extend(elements);
        }
    }
}

impl<E: ParentElement + Styled> Styled for FolioContextMenu<E> {
    fn style(&mut self) -> &mut StyleRefinement {
        if let Some(element) = &mut self.element {
            element.style()
        } else {
            &mut self._ignore_style
        }
    }
}

#[derive(Default)]
struct ContextMenuSharedState {
    menu_view: Option<Entity<FolioMenu>>,
    open: bool,
    position: Point<Pixels>,
    trigger_focus: Option<FocusHandle>,
    _subscription: Option<Subscription>,
}

impl Drop for ContextMenuSharedState {
    fn drop(&mut self) {
        if self.open {
            self.open = false;
            OPEN_CONTEXT_MENUS.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

pub struct FolioContextMenuState {
    element: Option<AnyElement>,
    draws_menu: Rc<Cell<bool>>,
    shared: Rc<RefCell<ContextMenuSharedState>>,
}

impl Default for FolioContextMenuState {
    fn default() -> Self {
        Self {
            element: None,
            draws_menu: Rc::default(),
            shared: Rc::new(RefCell::new(ContextMenuSharedState::default())),
        }
    }
}

struct DeferredFolioMenu {
    draws: Rc<Cell<bool>>,
    menu_view: Entity<FolioMenu>,
    position: Point<Pixels>,
    menu: Option<AnyElement>,
}

impl Element for DeferredFolioMenu {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if !self.draws.get() {
            return;
        }
        let mut menu = deferred(
            anchored().child(
                div()
                    .w(window.bounds().size.width)
                    .h(window.bounds().size.height)
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .child(
                        anchored()
                            .position(self.position)
                            .snap_to_window_with_margin(px(8.))
                            .anchor(Anchor::TopLeft)
                            .child(self.menu_view.clone()),
                    ),
            ),
        )
        .with_priority(gpui_kit::base::POPUP_PRIORITY)
        .into_any_element();
        menu.prepaint_as_root(bounds.origin, window.viewport_size().into(), window, cx);
        self.menu = Some(menu);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(menu) = &mut self.menu {
            menu.paint(window, cx);
        }
    }
}

impl<E: ParentElement + Styled + IntoElement + 'static> Element for FolioContextMenu<E> {
    type RequestLayoutState = FolioContextMenuState;
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        window.with_optional_element_state::<FolioContextMenuState, _>(id, |state, window| {
            let state = state.unwrap().unwrap_or_default();
            let (position, open, menu_view) = {
                let mut shared = state.shared.borrow_mut();
                shared.trigger_focus.get_or_insert_with(|| cx.focus_handle());
                (shared.position, shared.open, shared.menu_view.clone())
            };
            let draws_menu = Rc::new(Cell::new(false));
            let menu_element = menu_view
                .filter(|menu| {
                    let menu = menu.read(cx);
                    (open && !menu.is_empty()) || menu.motion_visible()
                })
                .map(|menu_view| DeferredFolioMenu {
                    draws: draws_menu.clone(),
                    menu_view,
                    position,
                    menu: None,
                });
            let mut element = self
                .element
                .take()
                .expect("FolioContextMenu element exists")
                .children(menu_element)
                .into_any_element();
            let layout_id = element.request_layout(window, cx);
            let out = FolioContextMenuState {
                element: Some(element),
                draws_menu,
                shared: state.shared.clone(),
            };
            ((layout_id, out), Some(state))
        })
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        if let Some(trigger_focus) = state.shared.borrow().trigger_focus.as_ref() {
            window.set_focus_handle(trigger_focus, cx);
        }
        let position = state.shared.borrow().position;
        state.draws_menu.set(bounds.contains(&position));
        if let Some(element) = &mut state.element {
            element.prepaint(window, cx);
        }
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let builder = self.menu.clone();
        let shared = state.shared.clone();
        let hitbox = hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase.bubble() && event.button == MouseButton::Right && hitbox.is_hovered(window) {
                cx.stop_propagation();
                open_context_menu(&shared, &builder, event.position, window, cx);
            }
        });
        if let Some(element) = &mut state.element {
            element.paint(window, cx);
        }
    }
}

fn open_context_menu(
    shared: &Rc<RefCell<ContextMenuSharedState>>,
    builder: &Option<Rc<MenuBuilder>>,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(builder) = builder else {
        return;
    };
    let previous_focus = window.focused(cx).and_then(|focused| {
        let state = shared.borrow();
        match state.menu_view.as_ref() {
            Some(menu) if menu.read(cx).focus_handle == focused => {
                menu.read(cx).previous_focus.clone()
            }
            _ => Some(focused),
        }
    });
    let trigger_focus = shared.borrow().trigger_focus.clone();
    let builder = builder.clone();
    let menu = FolioMenu::build(window, cx, move |menu, window, cx| builder(menu, window, cx));
    if menu.read(cx).is_empty() {
        return;
    }
    menu.update(cx, |menu, _| {
        menu.set_focus_handles(previous_focus.clone(), trigger_focus, previous_focus);
        menu.set_motion_origin(position);
    });
    menu.focus_handle(cx).focus(window, cx);

    let shared_dismiss = shared.clone();
    let menu_handle = menu.clone();
    let subscription = window.subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
        let was_open = {
            let mut state = shared_dismiss.borrow_mut();
            let was_open = state.open;
            if was_open {
                state.open = false;
                OPEN_CONTEXT_MENUS.fetch_sub(1, Ordering::Relaxed);
            }
            state._subscription = None;
            was_open
        };
        if was_open {
            menu_handle.update(cx, |menu, cx| menu.set_open(false, cx));
        }
        window.refresh();
    });

    {
        let mut state = shared.borrow_mut();
        state.position = position;
        if !state.open {
            state.open = true;
            OPEN_CONTEXT_MENUS.fetch_add(1, Ordering::Relaxed);
        }
        state.menu_view = Some(menu);
        state._subscription = Some(subscription);
    }
    window.refresh();
}

// ---------------------------------------------------------------------------
// Dropdown menu attachment (reuses Popover positioning engine with appearance(false))
// ---------------------------------------------------------------------------

pub trait FolioDropdownMenuExt:
    Styled + Selectable + InteractiveElement + IntoElement + 'static
{
    fn folio_dropdown_menu(
        self,
        f: impl Fn(FolioMenu, &mut Window, &mut Context<FolioMenu>) -> FolioMenu + 'static,
    ) -> FolioDropdownMenu<Self> {
        self.folio_dropdown_menu_with_anchor(Anchor::TopLeft, f)
    }

    fn folio_dropdown_menu_with_anchor(
        mut self,
        anchor: impl Into<Anchor>,
        f: impl Fn(FolioMenu, &mut Window, &mut Context<FolioMenu>) -> FolioMenu + 'static,
    ) -> FolioDropdownMenu<Self> {
        let id = self.interactivity().element_id.clone().unwrap_or(0.into());
        FolioDropdownMenu {
            id: SharedString::from(format!("folio-dropdown:{id:?}")).into(),
            anchor: anchor.into(),
            trigger: self,
            builder: Rc::new(f),
        }
    }
}

impl<T: Styled + Selectable + InteractiveElement + IntoElement + 'static> FolioDropdownMenuExt for T {}

#[derive(IntoElement)]
pub struct FolioDropdownMenu<T: Selectable + IntoElement + 'static> {
    id: ElementId,
    anchor: Anchor,
    trigger: T,
    builder: Rc<MenuBuilder>,
}

#[derive(Default)]
struct DropdownState {
    menu: Option<Entity<FolioMenu>>,
    generation: u64,
}

fn reveal_anchor(anchor: Anchor) -> RevealAnchor {
    match anchor {
        Anchor::TopLeft | Anchor::TopCenter | Anchor::LeftCenter => RevealAnchor::TopLeft,
        Anchor::TopRight | Anchor::RightCenter => RevealAnchor::TopRight,
        Anchor::BottomLeft | Anchor::BottomCenter => RevealAnchor::BottomLeft,
        Anchor::BottomRight => RevealAnchor::BottomRight,
    }
}

impl<T: Selectable + IntoElement + 'static> RenderOnce for FolioDropdownMenu<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let builder = self.builder.clone();
        let motion_anchor = reveal_anchor(self.anchor);
        let menu_state =
            window.use_keyed_state(self.id.clone(), cx, |_, _| DropdownState::default());

        Popover::new(SharedString::from(format!("folio-popover:{}", self.id)))
            .appearance(false)
            .overlay_closable(false)
            .trigger(self.trigger)
            .anchor(self.anchor)
            .content(move |_, window, cx| {
                let menu = match menu_state.read(cx).menu.clone() {
                    Some(menu) => menu,
                    None => {
                        let builder = builder.clone();
                        let previous_focus = window.focused(cx);
                        let menu = FolioMenu::build(window, cx, move |menu, window, cx| {
                            builder(menu, window, cx)
                        });
                        menu.update(cx, |menu, _| {
                            menu.set_focus_handles(previous_focus.clone(), None, previous_focus);
                            menu.set_motion_anchor(motion_anchor);
                        });
                        menu_state.update(cx, |state, _| {
                            state.menu = Some(menu.clone());
                        });
                        menu.focus_handle(cx).focus(window, cx);

                        let generation = menu_state.update(cx, |state, cx| {
                            state.generation = state.generation.wrapping_add(1);
                            state.menu = Some(menu.clone());
                            cx.notify();
                            state.generation
                        });
                        let popover_state = cx.entity().downgrade();
                        let menu_state_weak = menu_state.downgrade();
                        let closing_menu = menu.clone();
                        window
                            .subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                                closing_menu.update(cx, |menu, cx| menu.set_open(false, cx));
                                let popover_weak = popover_state.clone();
                                let menu_state_weak = menu_state_weak.clone();
                                window
                                    .spawn(cx, async move |cx| {
                                        cx.background_executor()
                                            .timer(std::time::Duration::from_millis(
                                                crate::ui::motion::POPOVER_REVEAL.exit_ms as u64
                                                    + 10,
                                            ))
                                            .await;
                                        let _ = cx.update(|window, cx| {
                                            let still_current = menu_state_weak
                                                .update(cx, |state, _| state.generation)
                                                .is_ok_and(|current| current == generation);
                                            if !still_current {
                                                return;
                                            }
                                            if let Some(popover) = popover_weak.upgrade() {
                                                popover.update(cx, |state, cx| {
                                                    state.dismiss(window, cx)
                                                });
                                            }
                                            let _ = menu_state_weak
                                                .update(cx, |state, _| state.menu = None);
                                        });
                                    })
                                    .detach();
                            })
                            .detach();
                        menu
                    }
                };
                div().child(menu)
            })
    }
}

/// Populate a Folio-styled context menu for code / plain-text `EditorState` views.
///
/// Replaces `gpui-component`'s native OS context menu with paper-chrome styling
/// and puts "Ask AI" first alongside Cut / Copy / Paste / Select All.
pub fn populate_editor_context_menu(
    menu: FolioMenu,
    editor: &Entity<gpui_kit::component::input::EditorState>,
    ask_ai_shortcut: Option<SharedString>,
    on_ask_ai: impl Fn(&mut Window, &mut App) + 'static,
    extra_top_items: Vec<FolioMenuItem>,
    cx: &mut Context<FolioMenu>,
) -> FolioMenu {
    let has_selection = !editor.read(cx).selected_range().is_empty();
    let editor_focus = editor.read(cx).focus_handle(cx);
    // The menu owns keyboard focus while the editor still owns the selection.
    editor.update(cx, |editor, cx| {
        editor.set_selection_focus(Some(menu.focus_handle.clone()), cx);
    });

    let dispatch_to_editor = |focus: FocusHandle, action: fn() -> Box<dyn Action>| {
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            focus.focus(window, cx);
            window.dispatch_action(action(), cx);
        }
    };

    let mut ask_item = FolioMenuItem::new(crate::i18n::workspace::MENU_ASK_AI.get())
        .icon(IconName::Sparkles)
        .on_click(move |_, window, cx| on_ask_ai(window, cx));
    if let Some(shortcut) = ask_ai_shortcut
        && !shortcut.is_empty()
    {
        ask_item = ask_item.shortcut(shortcut);
    }

    let mut menu = menu.min_w(px(180.)).item(ask_item);
    for item in extra_top_items {
        menu = menu.item(item);
    }
    menu.separator()
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_CUT.get())
                .icon(IconName::Scissors)
                .shortcut("Ctrl+X")
                .disabled(!has_selection)
                .on_click(dispatch_to_editor(editor_focus.clone(), || {
                    Box::new(gpui_kit::component::input::Cut)
                })),
        )
        .item(
            FolioMenuItem::new(crate::i18n::common::COPY.get())
                .icon(IconName::Copy)
                .shortcut("Ctrl+C")
                .disabled(!has_selection)
                .on_click(dispatch_to_editor(editor_focus.clone(), || {
                    Box::new(gpui_kit::component::input::Copy)
                })),
        )
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_PASTE.get())
                .icon(IconName::ClipboardPaste)
                .shortcut("Ctrl+V")
                .on_click(dispatch_to_editor(editor_focus.clone(), || {
                    Box::new(gpui_kit::component::input::Paste)
                })),
        )
        .separator()
        .item(
            FolioMenuItem::new(crate::i18n::workspace::MENU_SELECT_ALL.get())
                .icon(IconName::SquareDashed)
                .shortcut("Ctrl+A")
                .on_click(dispatch_to_editor(editor_focus, || {
                    Box::new(gpui_kit::component::input::SelectAll)
                })),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn submenu_placement_prefers_right_and_aligns_with_trigger_row() {
        let card = Bounds::new(point(px(200.), px(100.)), size(px(184.), px(260.)));
        let row = Bounds::new(point(px(204.), px(104.)), size(px(176.), px(26.)));
        let placement = compute_submenu_placement(
            Some(card),
            Some(row),
            px(172.),
            px(120.),
            size(px(1280.), px(720.)),
        );
        assert!(placement.fits_right);
        assert_eq!(placement.top_offset, px(0.));
    }

    #[::core::prelude::v1::test]
    fn submenu_placement_flips_left_and_clamps_near_bottom_edge() {
        let card = Bounds::new(point(px(1100.), px(520.)), size(px(184.), px(180.)));
        let row = Bounds::new(point(px(1104.), px(640.)), size(px(176.), px(26.)));
        let placement = compute_submenu_placement(
            Some(card),
            Some(row),
            px(172.),
            px(120.),
            size(px(1280.), px(720.)),
        );
        assert!(!placement.fits_right);
        // Clamped top is 720 - 120 - 8 = 592; relative to card top 520 => 72.
        assert_eq!(placement.top_offset, px(72.));
    }

    #[::core::prelude::v1::test]
    fn submenu_navigation_skips_separators_and_disabled_items() {
        let sub = FolioSubmenu::new()
            .item(FolioMenuItem::new("a").disabled(true))
            .separator()
            .item(FolioMenuItem::new("b"))
            .separator()
            .item(FolioMenuItem::new("c"));
        assert_eq!(next_clickable_index(&sub.items, None), Some(2));
        assert_eq!(next_clickable_index(&sub.items, Some(2)), Some(4));
        assert_eq!(next_clickable_index(&sub.items, Some(4)), Some(2));
        assert_eq!(prev_clickable_index(&sub.items, Some(2)), Some(4));
    }
}
